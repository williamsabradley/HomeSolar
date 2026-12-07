//! Unit 9 (trend explorer): saved trends, CSV export and window statistics.
//!
//! - Saved trends: `{id, name, config, created_at, updated_at}` rows in `saved_trends`. `config`
//!   is validated and normalised (see [`validate_config`]); unknown extra fields are kept.
//! - `GET /trends/export.csv`: a wide CSV (local-time timestamps, one column per tag), streamed,
//!   at most `ROW_CAP` rows.
//! - `GET /trends/stats`: per-tag statistics of a window (min/max/avg/first/last/delta, the
//!   energy integral of power tags, sample count) and the tier used.
use std::collections::HashMap;

use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, SecondsFormat, Utc};
use common::registers::Tag;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::PgPool;

use super::series::{bucket_source, choose_plan, parse_tier, source_aggs};
use super::util::{parse_time, resolve_tags};
use crate::tiering::{self, Plan, Tier};
use crate::{AppError, AppResult, AppState};

/// Hard row cap of a CSV export (`max_rows` may lower it).
pub const ROW_CAP: i64 = 500_000;
const MAX_NAME: usize = 100;
const MAX_TAGS: usize = 16;
/// Range presets the UI offers.
pub const PRESETS: [&str; 8] = ["1h", "6h", "24h", "7d", "30d", "90d", "1y", "all"];
const AXES: [&str; 3] = ["auto", "left", "right"];
const STYLES: [&str; 4] = ["line", "area", "step", "bar"];
const COMPARE: [&str; 4] = ["off", "day", "week", "month"];
/// Gaps between raw samples longer than this are not integrated (as in virtual `integral()`).
const MAX_GAP_S: f64 = 3600.0;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/trends", get(list).post(create))
        .route("/trends/export.csv", get(export_csv))
        .route("/trends/stats", get(stats))
        .route("/trends/{id}", get(get_one).put(update).delete(remove))
}

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

// ---------- saved trends ----------

#[derive(Serialize, sqlx::FromRow)]
pub struct SavedTrend {
    pub id: i32,
    pub name: String,
    pub config: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str = "id, name, config, created_at, updated_at";

/// Parse a request body as JSON, mapping any syntax error to a JSON 400.
fn parse_body(body: &Bytes) -> AppResult<Map<String, Value>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(bad("request body must be JSON"));
    }
    match serde_json::from_slice(body).map_err(|e| bad(format!("invalid JSON: {e}")))? {
        Value::Object(m) => Ok(m),
        _ => Err(bad("request body must be a JSON object")),
    }
}

fn validate_name(v: &Value) -> AppResult<String> {
    let s = v
        .as_str()
        .ok_or_else(|| bad("name must be a string"))?
        .trim();
    if s.is_empty() {
        return Err(bad("name must not be empty"));
    }
    if s.chars().count() > MAX_NAME {
        return Err(bad(format!("name is longer than {MAX_NAME} characters")));
    }
    Ok(s.to_string())
}

fn is_hex_color(s: &str) -> bool {
    s.strip_prefix('#').is_some_and(|h| {
        matches!(h.len(), 3 | 4 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit())
    })
}

fn one_of(v: Option<&Value>, what: &str, allowed: &[&str], dflt: &str) -> AppResult<Value> {
    match v {
        None | Some(Value::Null) => Ok(Value::from(dflt)),
        Some(Value::String(s)) if allowed.contains(&s.as_str()) => Ok(Value::from(s.as_str())),
        _ => Err(bad(format!("{what} must be one of {}", allowed.join("|")))),
    }
}

fn time_value(v: &Value, what: &str, now: DateTime<Utc>) -> AppResult<DateTime<Utc>> {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_i64() => n.to_string(),
        _ => return Err(bad(format!("{what} must be a time string or epoch ms"))),
    };
    parse_time(&s, now).map_err(|_| bad(format!("{what} is not a valid time: {s:?}")))
}

/// Validate and normalise a trend config. `known` holds the existing tag keys.
///
/// `{tags:[{key, color?, axis?=auto, style?=line, show_minmax?=true}] (1..16, unique keys),
///   range:{preset} | {from, to?=now}, compare?=off, follow?=false, refresh_s?=0, ...}`
pub fn validate_config(v: &Value, known: &[String]) -> AppResult<Value> {
    let mut cfg = v
        .as_object()
        .cloned()
        .ok_or_else(|| bad("config must be a JSON object"))?;
    let tags = cfg
        .get("tags")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("config.tags must be an array"))?;
    if tags.is_empty() || tags.len() > MAX_TAGS {
        return Err(bad(format!("config.tags must hold 1-{MAX_TAGS} tags")));
    }
    let mut seen = Vec::new();
    let mut out_tags = Vec::with_capacity(tags.len());
    for (i, t) in tags.iter().enumerate() {
        let mut t = t
            .as_object()
            .cloned()
            .ok_or_else(|| bad(format!("config.tags[{i}] must be an object")))?;
        let key = t
            .get("key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| bad(format!("config.tags[{i}].key must be a non-empty string")))?
            .to_string();
        if !known.contains(&key) {
            return Err(bad(format!("config.tags[{i}]: unknown tag {key:?}")));
        }
        if seen.contains(&key) {
            return Err(bad(format!("config.tags: tag {key:?} is listed twice")));
        }
        seen.push(key.clone());
        match t.get("color") {
            None | Some(Value::Null) => {
                t.remove("color");
            }
            Some(Value::String(c)) if c.is_empty() => {
                t.remove("color");
            }
            Some(Value::String(c)) if is_hex_color(c) => {}
            _ => {
                return Err(bad(format!(
                    "config.tags[{i}].color must be a hex color like #f5b301"
                )))
            }
        }
        let axis = one_of(
            t.get("axis"),
            &format!("config.tags[{i}].axis"),
            &AXES,
            "auto",
        )?;
        let style = one_of(
            t.get("style"),
            &format!("config.tags[{i}].style"),
            &STYLES,
            "line",
        )?;
        let minmax = match t.get("show_minmax") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            _ => {
                return Err(bad(format!(
                    "config.tags[{i}].show_minmax must be a boolean"
                )))
            }
        };
        t.insert("key".into(), Value::from(key));
        t.insert("axis".into(), axis);
        t.insert("style".into(), style);
        t.insert("show_minmax".into(), Value::Bool(minmax));
        out_tags.push(Value::Object(t));
    }
    cfg.insert("tags".into(), Value::Array(out_tags));

    let range = cfg
        .get("range")
        .and_then(Value::as_object)
        .ok_or_else(|| bad("config.range must be an object {preset} or {from,to}"))?;
    let range = if let Some(p) = range.get("preset").filter(|p| !p.is_null()) {
        match p.as_str() {
            Some(p) if PRESETS.contains(&p) => serde_json::json!({ "preset": p }),
            _ => {
                return Err(bad(format!(
                    "config.range.preset must be one of {}",
                    PRESETS.join("|")
                )))
            }
        }
    } else {
        let now = Utc::now();
        let from = range
            .get("from")
            .ok_or_else(|| bad("config.range needs a preset or from"))?;
        let to = range.get("to").cloned().unwrap_or(Value::from("now"));
        let f = time_value(from, "config.range.from", now)?;
        let t = time_value(&to, "config.range.to", now)?;
        if t <= f {
            return Err(bad("config.range.to must be after from"));
        }
        serde_json::json!({ "from": from, "to": to })
    };
    cfg.insert("range".into(), range);

    let compare = one_of(cfg.get("compare"), "config.compare", &COMPARE, "off")?;
    cfg.insert("compare".into(), compare);
    match cfg.get("follow") {
        None | Some(Value::Null) => {
            cfg.insert("follow".into(), Value::Bool(false));
        }
        Some(Value::Bool(_)) => {}
        _ => return Err(bad("config.follow must be a boolean")),
    }
    match cfg.get("refresh_s") {
        None | Some(Value::Null) => {
            cfg.insert("refresh_s".into(), Value::from(0));
        }
        Some(v) if v.as_f64().is_some_and(|n| (0.0..=86_400.0).contains(&n)) => {}
        _ => return Err(bad("config.refresh_s must be a number 0..86400")),
    }
    Ok(Value::Object(cfg))
}

async fn known_keys(pool: &PgPool) -> AppResult<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT key FROM tags")
        .fetch_all(pool)
        .await?)
}

async fn name_taken(pool: &PgPool, name: &str, except: Option<i32>) -> AppResult<()> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM saved_trends WHERE lower(name) = lower($1)
                        AND id IS DISTINCT FROM $2)",
    )
    .bind(name)
    .bind(except)
    .fetch_one(pool)
    .await?;
    if taken {
        return Err(bad(format!("a trend named {name:?} already exists")));
    }
    Ok(())
}

/// A concurrent insert/rename can still hit the unique index on `lower(name)`: report it as 400.
fn duplicate_name(e: sqlx::Error, name: &str) -> AppError {
    match &e {
        sqlx::Error::Database(d) if d.code().as_deref() == Some("23505") => {
            bad(format!("a trend named {name:?} already exists"))
        }
        _ => e.into(),
    }
}

fn parse_id(id: &str) -> AppResult<i32> {
    id.parse().map_err(|_| AppError::NotFound)
}

async fn fetch(pool: &PgPool, id: i32) -> AppResult<SavedTrend> {
    sqlx::query_as(&format!("SELECT {COLUMNS} FROM saved_trends WHERE id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)
}

async fn list(State(st): State<AppState>) -> AppResult<Json<Vec<SavedTrend>>> {
    let rows = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM saved_trends ORDER BY lower(name), id"
    ))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(rows))
}

async fn get_one(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<SavedTrend>> {
    Ok(Json(fetch(&st.pool, parse_id(&id)?).await?))
}

async fn create(State(st): State<AppState>, body: Bytes) -> AppResult<Json<SavedTrend>> {
    let b = parse_body(&body)?;
    let name = validate_name(b.get("name").unwrap_or(&Value::Null))?;
    let config = validate_config(
        b.get("config").unwrap_or(&Value::Null),
        &known_keys(&st.pool).await?,
    )?;
    name_taken(&st.pool, &name, None).await?;
    let row = sqlx::query_as(&format!(
        "INSERT INTO saved_trends (name, config) VALUES ($1, $2) RETURNING {COLUMNS}"
    ))
    .bind(&name)
    .bind(&config)
    .fetch_one(&st.pool)
    .await
    .map_err(|e| duplicate_name(e, &name))?;
    Ok(Json(row))
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> AppResult<Json<SavedTrend>> {
    let id = parse_id(&id)?;
    let cur = fetch(&st.pool, id).await?;
    let b = parse_body(&body)?;
    let name = match b.get("name") {
        Some(v) => validate_name(v)?,
        None => cur.name,
    };
    let config = match b.get("config") {
        Some(v) => validate_config(v, &known_keys(&st.pool).await?)?,
        None => cur.config,
    };
    name_taken(&st.pool, &name, Some(id)).await?;
    let row = sqlx::query_as(&format!(
        "UPDATE saved_trends SET name = $2, config = $3, updated_at = now() WHERE id = $1
         RETURNING {COLUMNS}"
    ))
    .bind(id)
    .bind(&name)
    .bind(&config)
    .fetch_optional(&st.pool)
    .await
    .map_err(|e| duplicate_name(e, &name))?
    .ok_or(AppError::NotFound)?;
    Ok(Json(row))
}

async fn remove(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Json<Value>> {
    let id = parse_id(&id)?;
    let r = sqlx::query("DELETE FROM saved_trends WHERE id = $1")
        .bind(id)
        .execute(&st.pool)
        .await?;
    if r.rows_affected() == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

// ---------- shared query helpers ----------

/// Parse `from`/`to` (defaults `now-24h`/`now`); `to` must be after `from`.
fn window(from: Option<&str>, to: Option<&str>) -> AppResult<(DateTime<Utc>, DateTime<Utc>)> {
    let now = Utc::now();
    let from = parse_time(from.unwrap_or("now-24h"), now)?;
    let to = parse_time(to.unwrap_or("now"), now)?;
    if to <= from {
        return Err(bad("to must be after from"));
    }
    Ok((from, to))
}

/// Resolve tags, dropping repeats (first occurrence wins).
async fn unique_tags(pool: &PgPool, list: &str) -> AppResult<Vec<Tag>> {
    let mut tags = resolve_tags(pool, list).await?;
    let mut seen = Vec::new();
    tags.retain(|t| {
        let fresh = !seen.contains(&t.id);
        seen.push(t.id);
        fresh
    });
    if tags.len() > 64 {
        return Err(bad("at most 64 tags"));
    }
    Ok(tags)
}

fn truthy(v: Option<&str>) -> bool {
    matches!(
        v.map(str::trim),
        Some("1" | "true" | "yes" | "on" | "TRUE" | "True")
    )
}

// ---------- CSV export ----------

#[derive(Deserialize)]
pub struct ExportQuery {
    pub tags: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Re-bucket to at most this many rows with automatic tier choice (like `/series`).
    pub points: Option<i64>,
    /// raw | 1m | 15m | 1h | 1d. Without `points`: that tier's native rows.
    pub tier: Option<String>,
    /// Add `<key>_min,<key>_max` columns.
    pub minmax: Option<String>,
    /// Lower row cap (1..ROW_CAP).
    pub max_rows: Option<i64>,
}

/// Format a value for CSV: rounded to 6 decimals, empty when not finite.
pub fn csv_num(v: f64) -> String {
    if !v.is_finite() {
        return String::new();
    }
    let r = (v * 1e6).round() / 1e6;
    if r == 0.0 {
        "0".into()
    } else {
        format!("{r}")
    }
}

/// Local-time ISO 8601 timestamp with offset, e.g. `2026-12-07T08:00:00+08:00`.
pub fn local_iso(ts: DateTime<Utc>, tz: chrono_tz::Tz) -> String {
    ts.with_timezone(&tz)
        .to_rfc3339_opts(SecondsFormat::AutoSi, false)
}

/// CSV header: `timestamp,<key>[,<key>_min,<key>_max]...`.
pub fn csv_header(keys: &[String], minmax: bool) -> String {
    let mut h = String::from("timestamp");
    for k in keys {
        h.push(',');
        h.push_str(k);
        if minmax {
            h.push_str(&format!(",{k}_min,{k}_max"));
        }
    }
    h.push('\n');
    h
}

type Cell = Option<(f64, f64, f64)>;

fn csv_row(out: &mut String, ts: DateTime<Utc>, tz: chrono_tz::Tz, cells: &[Cell], minmax: bool) {
    out.push_str(&local_iso(ts, tz));
    for c in cells {
        match c {
            Some((v, lo, hi)) => {
                out.push(',');
                out.push_str(&csv_num(*v));
                if minmax {
                    out.push(',');
                    out.push_str(&csv_num(*lo));
                    out.push(',');
                    out.push_str(&csv_num(*hi));
                }
            }
            None => out.push_str(if minmax { ",,," } else { "," }),
        }
    }
    out.push('\n');
}

/// What to read for an export.
struct ExportPlan {
    plan: Plan,
    /// Tier actually read (1h for local-day buckets of the 1d tier).
    source: Tier,
    tz: &'static str,
    /// Native raw rows (no re-bucketing).
    raw_rows: bool,
}

async fn export_plan(
    st: &AppState,
    q: &ExportQuery,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    cap: i64,
) -> AppResult<ExportPlan> {
    let forced = parse_tier(q.tier.as_deref())?;
    let plan = match (forced, q.points) {
        (Some(t), None) => Plan {
            tier: t,
            bucket_s: t.bucket_s(),
        },
        (_, points) => {
            let points = points.unwrap_or(1000).clamp(10, cap.max(10));
            choose_plan(&st.pool, from, to, points, forced).await?
        }
    };
    if plan.bucket_s == 0 {
        return Ok(ExportPlan {
            plan,
            source: Tier::Raw,
            tz: "UTC",
            raw_rows: true,
        });
    }
    let (source, tz) = bucket_source(st, plan, from.timestamp_millis()).await?;
    Ok(ExportPlan {
        plan,
        source,
        tz,
        raw_rows: false,
    })
}

/// For raw exports: the first timestamp left out by the row cap (rows are distinct timestamps
/// across all tags), if any.
///
/// First bound the search cheaply: the earliest per-tag (cap+1)-th sample (an index scan of at most
/// `cap` rows per tag) has at least `cap` distinct timestamps before it. Then find the exact
/// (cap+1)-th distinct timestamp below that bound, which scans at most `tags x cap` rows.
async fn raw_cutoff(
    pool: &PgPool,
    ids: &[i32],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    cap: i64,
) -> AppResult<Option<DateTime<Utc>>> {
    let bound: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT min(c.ts) FROM unnest($1::int4[]) AS t(id) CROSS JOIN LATERAL (
             SELECT ts FROM samples WHERE tag_id = t.id AND ts >= $2 AND ts < $3
             ORDER BY ts OFFSET $4 LIMIT 1) c",
    )
    .bind(ids)
    .bind(from)
    .bind(to)
    .bind(cap)
    .fetch_one(pool)
    .await?;
    let Some(bound) = bound else {
        // No tag has more than `cap` samples, but together they may still have more distinct
        // timestamps: at most tags x cap rows to look at.
        return distinct_cutoff(pool, ids, from, to, cap).await;
    };
    Ok(Some(
        distinct_cutoff(pool, ids, from, bound, cap)
            .await?
            .unwrap_or(bound),
    ))
}

/// The (cap+1)-th distinct sample timestamp of `ids` in `[from, to)`.
async fn distinct_cutoff(
    pool: &PgPool,
    ids: &[i32],
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    cap: i64,
) -> AppResult<Option<DateTime<Utc>>> {
    Ok(sqlx::query_scalar(
        "SELECT ts FROM (SELECT DISTINCT ts FROM samples
                         WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3) d
         ORDER BY ts OFFSET $4 LIMIT 1",
    )
    .bind(ids)
    .bind(from)
    .bind(to)
    .bind(cap)
    .fetch_optional(pool)
    .await?)
}

/// Start of the output bucket holding `ts` (same `time_bucket` call as the export query).
async fn bucket_floor(
    pool: &PgPool,
    ts: DateTime<Utc>,
    bucket_s: i64,
    tz: &str,
) -> AppResult<DateTime<Utc>> {
    Ok(
        sqlx::query_scalar("SELECT time_bucket(make_interval(secs => $1), $2::timestamptz, $3)")
            .bind(bucket_s as f64)
            .bind(ts)
            .bind(tz)
            .fetch_one(pool)
            .await?,
    )
}

async fn export_csv(
    State(st): State<AppState>,
    Query(q): Query<ExportQuery>,
) -> AppResult<Response> {
    let (from, to) = window(q.from.as_deref(), q.to.as_deref())?;
    let cap = q.max_rows.unwrap_or(ROW_CAP).clamp(1, ROW_CAP);
    let minmax = truthy(q.minmax.as_deref());
    let tags = unique_tags(&st.pool, &q.tags).await?;
    let ep = export_plan(&st, &q, from, to, cap).await?;
    let ids: Vec<i32> = tags.iter().map(|t| t.id).collect();

    // Row cap: cut the window where it would be exceeded (also enforced while streaming).
    let mut end = to;
    if ep.raw_rows {
        if let Some(c) = raw_cutoff(&st.pool, &ids, from, to, cap).await? {
            end = c;
        }
    } else {
        // Keep `cap` whole output buckets, counted from the one holding `from`; cutting on a
        // bucket boundary means the last row is never a partial bucket.
        let first = bucket_floor(&st.pool, from, ep.plan.bucket_s, ep.tz).await?;
        let max_end = bucket_floor(
            &st.pool,
            first + chrono::Duration::seconds(ep.plan.bucket_s * cap),
            ep.plan.bucket_s,
            ep.tz,
        )
        .await?;
        if max_end > from && max_end < to {
            end = max_end;
        }
    }
    let truncated = end < to;

    let local = st.cfg.timezone;
    let keys: Vec<String> = tags.iter().map(|t| t.key.clone()).collect();
    let header_line = csv_header(&keys, minmax);
    let use_last: Vec<bool> = tags.iter().map(|t| tiering::uses_last(&t.kind)).collect();
    let col_of: HashMap<i32, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let pool = st.pool.clone();
    let bucket_s = ep.plan.bucket_s;
    let (source, tz, raw_rows) = (ep.source, ep.tz, ep.raw_rows);
    tokio::spawn(async move {
        let job = StreamJob {
            pool,
            ids,
            from,
            to: end,
            bucket_s,
            source,
            tz,
            raw_rows,
            local,
            minmax,
            cap,
            use_last,
            col_of,
        };
        if tx.send(Ok(Bytes::from(header_line))).await.is_err() {
            return;
        }
        if let Err(e) = job.run(&tx).await {
            tracing::warn!("csv export failed: {e:#}");
            let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
        }
    });
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });

    let fmt_day = |d: DateTime<Utc>| d.with_timezone(&local).format("%Y%m%d-%H%M").to_string();
    let name = format!("trend-{}-{}.csv", fmt_day(from), fmt_day(to));
    let mut res = Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert("x-tier", HeaderValue::from_static(ep.plan.tier.name()));
    h.insert("x-bucket-s", HeaderValue::from(ep.plan.bucket_s));
    h.insert("x-row-cap", HeaderValue::from(cap));
    h.insert(
        "x-truncated",
        HeaderValue::from_static(if truncated { "true" } else { "false" }),
    );
    if truncated {
        if let Ok(v) = HeaderValue::from_str(&local_iso(end, local)) {
            h.insert("x-truncated-at", v);
        }
    }
    Ok(res)
}

struct StreamJob {
    pool: PgPool,
    ids: Vec<i32>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    bucket_s: i64,
    source: Tier,
    tz: &'static str,
    raw_rows: bool,
    local: chrono_tz::Tz,
    minmax: bool,
    cap: i64,
    use_last: Vec<bool>,
    col_of: HashMap<i32, usize>,
}

type SrcRow = (i32, DateTime<Utc>, f64, f64, f64, f64);

impl StreamJob {
    async fn run(
        &self,
        tx: &tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    ) -> anyhow::Result<()> {
        use futures::TryStreamExt;
        const FLUSH: usize = 64 * 1024;
        let sql;
        let mut rows = if self.raw_rows {
            sql = "SELECT tag_id, ts, value, value, value, value FROM samples
                   WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3 ORDER BY ts, tag_id"
                .to_string();
            sqlx::query_as::<_, SrcRow>(&sql)
                .bind(&self.ids)
                .bind(self.from)
                .bind(self.to)
                .fetch(&self.pool)
        } else {
            let (table, col) = self.source.table();
            let (aggs, lower, op) = source_aggs(self.source, self.from);
            sql = format!(
                "SELECT tag_id, time_bucket(make_interval(secs => $4), {col}, $5) AS b, {aggs}
                 FROM {table} WHERE tag_id = ANY($1) AND {col} {op} $2 AND {col} < $3
                 GROUP BY 1, 2 ORDER BY 2, 1"
            );
            sqlx::query_as::<_, SrcRow>(&sql)
                .bind(&self.ids)
                .bind(lower)
                .bind(self.to)
                .bind(self.bucket_s as f64)
                .bind(self.tz)
                .fetch(&self.pool)
        };
        let from_ms = self.from.timestamp_millis();
        let n = self.ids.len();
        let mut buf = String::with_capacity(FLUSH + 1024);
        let mut cur: Option<DateTime<Utc>> = None;
        let mut cells: Vec<Cell> = vec![None; n];
        let mut written = 0i64;
        while let Some((id, ts, avg, lo, hi, last)) = rows.try_next().await? {
            // An aggregate row straddling `from` may land in an output bucket that ends before
            // `from` (local-day buckets): skip it, as /series does.
            if !self.raw_rows && ts.timestamp_millis() + self.bucket_s * 1000 <= from_ms {
                continue;
            }
            if cur != Some(ts) {
                if let Some(c) = cur {
                    csv_row(&mut buf, c, self.local, &cells, self.minmax);
                    written += 1;
                    cells.iter_mut().for_each(|x| *x = None);
                    if written >= self.cap {
                        cur = None;
                        break;
                    }
                    if buf.len() >= FLUSH {
                        let chunk =
                            std::mem::replace(&mut buf, String::with_capacity(FLUSH + 1024));
                        if tx.send(Ok(Bytes::from(chunk))).await.is_err() {
                            return Ok(()); // client went away
                        }
                    }
                }
                cur = Some(ts);
            }
            if let Some(&i) = self.col_of.get(&id) {
                let v = if self.use_last[i] { last } else { avg };
                cells[i] = Some((v, lo, hi));
            }
        }
        if let Some(c) = cur {
            if written < self.cap {
                csv_row(&mut buf, c, self.local, &cells, self.minmax);
            }
        }
        if !buf.is_empty() {
            let _ = tx.send(Ok(Bytes::from(buf))).await;
        }
        Ok(())
    }
}

// ---------- stats ----------

#[derive(Deserialize)]
pub struct StatsQuery {
    pub tags: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Resolution hint for the automatic tier choice (default 2000).
    pub points: Option<i64>,
    pub tier: Option<String>,
}

#[derive(Serialize, Debug, Default)]
pub struct TagStats {
    pub tag_id: i32,
    pub key: String,
    pub name: String,
    pub unit: String,
    pub kind: String,
    /// Raw samples covered.
    pub count: i64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub avg: Option<f64>,
    pub first: Option<f64>,
    pub first_ts: Option<i64>,
    pub last: Option<f64>,
    pub last_ts: Option<i64>,
    /// last − first
    pub delta: Option<f64>,
    /// Time integral in kWh, for gauge tags in W or kW (null otherwise).
    pub integral_kwh: Option<f64>,
}

#[derive(Serialize)]
pub struct StatsResponse {
    pub from: i64,
    pub to: i64,
    pub tier: &'static str,
    /// Native bucket of the tier read (0 = raw samples).
    pub bucket_s: i64,
    pub stats: Vec<TagStats>,
}

/// kWh per (unit·second) for power units, None for other units.
pub fn kwh_factor(unit: &str) -> Option<f64> {
    match unit.trim() {
        "W" => Some(1.0 / 3.6e6),
        "kW" => Some(1.0 / 3600.0),
        _ => None,
    }
}

type StatRow = (
    i32,
    i64,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<f64>,
);

async fn stats(
    State(st): State<AppState>,
    Query(q): Query<StatsQuery>,
) -> AppResult<Json<StatsResponse>> {
    let (from, to) = window(q.from.as_deref(), q.to.as_deref())?;
    let forced = parse_tier(q.tier.as_deref())?;
    let points = q.points.unwrap_or(2000).clamp(10, 20000);
    let tags = unique_tags(&st.pool, &q.tags).await?;
    let plan = choose_plan(&st.pool, from, to, points, forced).await?;
    let tier = plan.tier;
    let ids: Vec<i32> = tags.iter().map(|t| t.id).collect();
    let power: Vec<i32> = tags
        .iter()
        .filter(|t| t.kind == "gauge" && kwh_factor(&t.unit).is_some())
        .map(|t| t.id)
        .collect();

    let rows: Vec<StatRow> = if tier == Tier::Raw {
        sqlx::query_as(
            "SELECT tag_id, count(*)::int8, min(value), max(value), avg(value),
                    first(value, ts), last(value, ts), min(ts), max(ts), NULL::float8
             FROM samples WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3 GROUP BY tag_id",
        )
        .bind(&ids)
        .bind(from)
        .bind(to)
        .fetch_all(&st.pool)
        .await?
    } else {
        // Buckets straddling `from` are included; the integral only counts their overlap.
        let (table, _) = tier.table();
        sqlx::query_as(&format!(
            "SELECT tag_id, sum(count)::int8, min(min), max(max),
                    (sum(avg * count) / sum(count))::float8, first(avg, bucket), last(last, bucket),
                    min(bucket), max(bucket),
                    sum(avg * extract(epoch FROM least(bucket + make_interval(secs => $4), $3)
                                                - greatest(bucket, $2))::float8)::float8
             FROM {table}
             WHERE tag_id = ANY($1) AND bucket > $2 - make_interval(secs => $4) AND bucket < $3
             GROUP BY tag_id"
        ))
        .bind(&ids)
        .bind(from)
        .bind(to)
        .bind(tier.bucket_s() as f64)
        .fetch_all(&st.pool)
        .await?
    };

    // Raw integral (trapezoid, gaps > 1 h skipped), computed in SQL.
    let mut raw_integral: HashMap<i32, f64> = HashMap::new();
    if tier == Tier::Raw && !power.is_empty() {
        let r: Vec<(i32, Option<f64>)> = sqlx::query_as(
            "SELECT tag_id, sum(CASE WHEN dt > 0 AND dt <= $4 THEN (value + pv) / 2 * dt END)
             FROM (SELECT tag_id, value, lag(value) OVER w AS pv,
                          extract(epoch FROM ts - lag(ts) OVER w)::float8 AS dt
                   FROM samples WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3
                   WINDOW w AS (PARTITION BY tag_id ORDER BY ts)) s
             GROUP BY tag_id",
        )
        .bind(&power)
        .bind(from)
        .bind(to)
        .bind(MAX_GAP_S)
        .fetch_all(&st.pool)
        .await?;
        raw_integral = r
            .into_iter()
            .map(|(id, v)| (id, v.unwrap_or(0.0)))
            .collect();
    }

    // Exact first/last from raw samples where raw still covers them (aggregate tiers only
    // know bucket means). The raw first sample counts only when it lies in the window's first
    // aggregate bucket, i.e. raw has not been rolled out past the start of the data.
    let mut first_raw: HashMap<i32, (DateTime<Utc>, f64)> = HashMap::new();
    let mut last_raw: HashMap<i32, (DateTime<Utc>, f64)> = HashMap::new();
    if tier != Tier::Raw {
        let edge = |dir: &'static str| {
            format!(
                "SELECT t.id, c.ts, c.value FROM unnest($1::int4[]) AS t(id) CROSS JOIN LATERAL (
                     SELECT ts, value FROM samples WHERE tag_id = t.id AND ts >= $2 AND ts < $3
                     ORDER BY ts {dir} LIMIT 1) c"
            )
        };
        let r: Vec<(i32, DateTime<Utc>, f64)> = sqlx::query_as(&edge("ASC"))
            .bind(&ids)
            .bind(from)
            .bind(to)
            .fetch_all(&st.pool)
            .await?;
        first_raw = r.into_iter().map(|(i, t, v)| (i, (t, v))).collect();
        let r: Vec<(i32, DateTime<Utc>, f64)> = sqlx::query_as(&edge("DESC"))
            .bind(&ids)
            .bind(from)
            .bind(to)
            .fetch_all(&st.pool)
            .await?;
        last_raw = r.into_iter().map(|(i, t, v)| (i, (t, v))).collect();
    }

    let stats = tags
        .into_iter()
        .map(|t| {
            let mut s = TagStats {
                tag_id: t.id,
                key: t.key.clone(),
                name: t.name.clone(),
                unit: t.unit.clone(),
                kind: t.kind.clone(),
                ..Default::default()
            };
            let Some(r) = rows.iter().find(|r| r.0 == t.id) else {
                return s;
            };
            s.count = r.1;
            s.min = r.2;
            s.max = r.3;
            s.avg = r.4;
            s.first = r.5;
            s.last = r.6;
            // Aggregate bucket starts: clamp to the window.
            s.first_ts = r.7.map(|d| d.max(from).timestamp_millis());
            s.last_ts = r.8.map(|d| d.max(from).timestamp_millis());
            let first_bucket_end =
                r.7.map(|d| d.max(from) + chrono::Duration::seconds(tier.bucket_s()));
            if let Some((ts, v)) = first_raw
                .get(&t.id)
                .filter(|(ts, _)| first_bucket_end.is_some_and(|e| *ts <= e))
            {
                s.first = Some(*v);
                s.first_ts = Some(ts.timestamp_millis());
            }
            if let Some((ts, v)) = last_raw.get(&t.id) {
                s.last = Some(*v);
                s.last_ts = Some(ts.timestamp_millis());
            }
            s.delta = match (s.first, s.last) {
                (Some(a), Some(b)) => Some(b - a),
                _ => None,
            };
            if power.contains(&t.id) {
                let f = kwh_factor(&t.unit).unwrap_or(0.0);
                let unit_s = if tier == Tier::Raw {
                    raw_integral.get(&t.id).copied()
                } else {
                    r.9
                };
                s.integral_kwh = unit_s.map(|v| ((v * f) * 1e6).round() / 1e6);
            }
            s
        })
        .collect();

    Ok(Json(StatsResponse {
        from: from.timestamp_millis(),
        to: to.timestamp_millis(),
        tier: tier.name(),
        bucket_s: tier.bucket_s(),
        stats,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn known() -> Vec<String> {
        vec!["pv_power".into(), "load_power".into()]
    }

    #[test]
    fn config_normalised() {
        let c = validate_config(
            &json!({"tags":[{"key":"pv_power","color":"#f5b301"},{"key":"load_power","axis":"right","style":"area","show_minmax":true}],
                    "range":{"preset":"24h"},"extra":1}),
            &known(),
        )
        .unwrap();
        assert_eq!(c["tags"][0]["axis"], "auto");
        assert_eq!(c["tags"][0]["style"], "line");
        assert_eq!(c["tags"][0]["show_minmax"], true);
        assert_eq!(c["tags"][1]["axis"], "right");
        assert_eq!(c["compare"], "off");
        assert_eq!(c["follow"], false);
        assert_eq!(c["extra"], 1);
        let c = validate_config(
            &json!({"tags":[{"key":"pv_power"}],"range":{"from":1700000000000i64,"to":"2023-11-15T00:00:00Z"}}),
            &known(),
        )
        .unwrap();
        assert_eq!(c["range"]["from"], 1700000000000i64);
    }

    #[test]
    fn config_rejected() {
        let bad = [
            json!(null),
            json!({"tags":[],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"nope"}],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"pv_power"},{"key":"pv_power"}],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"pv_power","axis":"middle"}],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"pv_power","style":"pie"}],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"pv_power","color":"red"}],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"pv_power","show_minmax":"yes"}],"range":{"preset":"24h"}}),
            json!({"tags":[{"key":"pv_power"}],"range":{"preset":"2h"}}),
            json!({"tags":[{"key":"pv_power"}],"range":{"from":"garbage"}}),
            json!({"tags":[{"key":"pv_power"}],"range":{"from":"now","to":"now-1h"}}),
            json!({"tags":[{"key":"pv_power"}]}),
            json!({"tags":[{"key":"pv_power"}],"range":{"preset":"1h"},"compare":"year"}),
            json!({"tags":[{"key":"pv_power"}],"range":{"preset":"1h"},"refresh_s":-1}),
        ];
        for b in bad {
            assert!(validate_config(&b, &known()).is_err(), "{b}");
        }
    }

    #[test]
    fn csv_formatting() {
        assert_eq!(csv_num(1.0), "1");
        assert_eq!(csv_num(0.1 + 0.2), "0.3");
        assert_eq!(csv_num(-0.0), "0");
        assert_eq!(csv_num(f64::NAN), "");
        assert_eq!(
            csv_header(&["a".into(), "b".into()], true),
            "timestamp,a,a_min,a_max,b,b_min,b_max\n"
        );
        let ts = DateTime::parse_from_rfc3339("2026-12-07T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            local_iso(ts, chrono_tz::Australia::Perth),
            "2026-12-07T08:00:00+08:00"
        );
        let mut s = String::new();
        csv_row(
            &mut s,
            ts,
            chrono_tz::UTC,
            &[Some((1.5, 1.0, 2.0)), None],
            true,
        );
        assert_eq!(s, "2026-12-07T00:00:00+00:00,1.5,1,2,,,\n");
    }

    #[test]
    fn power_units() {
        assert_eq!(kwh_factor("V"), None);
        assert_eq!(kwh_factor("kW"), Some(1.0 / 3600.0));
        assert!((3600.0 * 1000.0 * kwh_factor("W").unwrap() - 1.0).abs() < 1e-12);
    }
}
