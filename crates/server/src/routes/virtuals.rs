//! Unit 11 (virtual/derived tags): CRUD, expression validation and history backfill.
//!
//! Virtual tags are rows of `tags` with `source='virtual'` and an `expression` (see
//! `common::expr`); the collector evaluates them every poll. They are created with
//! `user_modified=true` so registers.yaml seeding never touches them.
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use axum::{
    extract::{Path, State},
    routing::{get, post, put},
    Json, Router,
};
use chrono::{DateTime, Duration, DurationRound, Utc};
use common::expr::{local_day, secs_since_local_midnight, Expr, SlotState};
use common::registers::{Tag, TAG_COLUMNS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use super::tags::{parse_body, validate_key, KINDS};
use super::util::parse_time;
use crate::tiering::{self, Tier};
use crate::{AppError, AppResult, AppState};

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

const MAX_EXPRESSION: usize = 2000;

/// A virtual tag with its latest value.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct VirtualOut {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub tag: Tag,
    pub latest_ts: Option<DateTime<Utc>>,
    pub latest_value: Option<f64>,
}

async fn fetch(pool: &PgPool, id: &str) -> AppResult<VirtualOut> {
    let cols = TAG_COLUMNS
        .split(", ")
        .map(|c| format!("t.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    sqlx::query_as(&format!(
        "SELECT {cols}, l.ts AS latest_ts, l.value AS latest_value
         FROM tags t LEFT JOIN tag_latest l ON l.tag_id = t.id
         WHERE t.source = 'virtual' AND (t.id = $1 OR t.key = $2)"
    ))
    .bind(id.parse::<i32>().ok())
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)
}

async fn list(State(st): State<AppState>) -> AppResult<Json<Vec<VirtualOut>>> {
    let cols = TAG_COLUMNS
        .split(", ")
        .map(|c| format!("t.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = sqlx::query_as(&format!(
        "SELECT {cols}, l.ts AS latest_ts, l.value AS latest_value
         FROM tags t LEFT JOIN tag_latest l ON l.tag_id = t.id
         WHERE t.source = 'virtual' ORDER BY t.key"
    ))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(rows))
}

// ---------------------------------------------------------------------------------------------
// Validation

/// An expression problem: message and optional character position.
#[derive(Debug, Clone, PartialEq)]
pub struct ExprProblem {
    pub message: String,
    pub position: Option<usize>,
}

impl ExprProblem {
    fn new(message: impl Into<String>, position: Option<usize>) -> Self {
        Self {
            message: message.into(),
            position,
        }
    }
}

/// Minimal view of a tag for reference checks.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TagRef {
    pub id: i32,
    pub key: String,
    pub source: String,
    pub expression: Option<String>,
    pub enabled: bool,
}

async fn all_refs<'e, E: sqlx::PgExecutor<'e>>(ex: E) -> sqlx::Result<Vec<TagRef>> {
    sqlx::query_as("SELECT id, key, source, expression, enabled FROM tags")
        .fetch_all(ex)
        .await
}

/// Serialize virtual-tag definition changes so two concurrent edits cannot together form a
/// reference cycle that each check alone would miss.
async fn lock_definitions(tx: &mut sqlx::PgConnection) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(1100011)")
        .execute(tx)
        .await
        .map(|_| ())
}

/// Parse `src` as the expression of the virtual tag `self_key` (None for a preview) and check
/// that every reference exists and no reference cycle results. Returns the parsed expression
/// and warnings (references to disabled tags).
pub fn check_expression(
    src: &str,
    self_key: Option<&str>,
    tags: &[TagRef],
) -> Result<(Expr, Vec<String>), ExprProblem> {
    if src.chars().count() > MAX_EXPRESSION {
        return Err(ExprProblem::new(
            format!("expression must be at most {MAX_EXPRESSION} characters"),
            None,
        ));
    }
    let expr = Expr::parse(src).map_err(|e| ExprProblem::new(e.message, Some(e.position)))?;
    let by_key: HashMap<&str, &TagRef> = tags.iter().map(|t| (t.key.as_str(), t)).collect();
    let mut warnings = Vec::new();
    for (k, pos) in expr.refs_with_pos() {
        if Some(k.as_str()) == self_key {
            return Err(ExprProblem::new(
                format!("a virtual tag cannot reference itself ({k})"),
                Some(pos),
            ));
        }
        match by_key.get(k.as_str()) {
            None => {
                return Err(ExprProblem::new(format!("unknown tag '{k}'"), Some(pos)));
            }
            Some(t) if !t.enabled => {
                let w = format!("{k} is disabled (no values until it is enabled)");
                if !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            _ => {}
        }
    }
    if let Some(me) = self_key {
        if let Some(path) = find_cycle(me, &expr.refs(), tags) {
            return Err(ExprProblem::new(
                format!("reference cycle: {}", path.join(" -> ")),
                None,
            ));
        }
    }
    Ok((expr, warnings))
}

/// If giving `me` references `refs` creates a cycle, return the path `me -> ... -> me`.
fn find_cycle(me: &str, refs: &[String], tags: &[TagRef]) -> Option<Vec<String>> {
    let deps: HashMap<&str, Vec<String>> = tags
        .iter()
        .filter(|t| t.source == "virtual" && t.key != me)
        .map(|t| {
            let r = t
                .expression
                .as_deref()
                .and_then(|s| Expr::parse(s).ok())
                .map(|e| e.refs())
                .unwrap_or_default();
            (t.key.as_str(), r)
        })
        .collect();
    fn dfs(
        k: &str,
        me: &str,
        deps: &HashMap<&str, Vec<String>>,
        seen: &mut HashSet<String>,
        path: &mut Vec<String>,
    ) -> bool {
        path.push(k.to_string());
        if k == me {
            return true;
        }
        if seen.insert(k.to_string()) {
            for r in deps.get(k).map(|v| v.as_slice()).unwrap_or_default() {
                if dfs(r, me, deps, seen, path) {
                    return true;
                }
            }
        }
        path.pop();
        false
    }
    let mut seen = HashSet::new();
    for r in refs {
        let mut path = vec![me.to_string()];
        if dfs(r, me, &deps, &mut seen, &mut path) {
            return Some(path);
        }
    }
    None
}

fn check_text(field: &str, v: &str, required: bool, max: usize) -> AppResult<()> {
    if required && v.trim().is_empty() {
        return Err(bad(format!("{field} must not be empty")));
    }
    if v.chars().count() > max {
        return Err(bad(format!("{field} must be at most {max} characters")));
    }
    Ok(())
}

fn check_kind(kind: &str) -> AppResult<()> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(bad(format!("kind must be one of {}", KINDS.join(", "))))
    }
}

fn problem_to_error(p: ExprProblem) -> AppError {
    match p.position {
        Some(pos) => bad(format!("{} (at position {pos})", p.message)),
        None => bad(p.message),
    }
}

// ---------------------------------------------------------------------------------------------
// CRUD

#[derive(Debug, Deserialize)]
struct NewVirtual {
    key: String,
    name: String,
    #[serde(default)]
    unit: String,
    grp: Option<String>,
    kind: Option<String>,
    expression: String,
    enabled: Option<bool>,
    #[serde(default)]
    description: String,
}

async fn create(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<VirtualOut>> {
    let n: NewVirtual = parse_body(body)?;
    let key = n.key.trim();
    validate_key(key)?;
    if common::expr::is_reserved(key) {
        return Err(bad(format!(
            "{key} is a function or constant name and cannot be a tag key"
        )));
    }
    let name = n.name.trim();
    let unit = n.unit.trim();
    let grp = n.grp.as_deref().map(str::trim).unwrap_or("virtual");
    let kind = n.kind.as_deref().unwrap_or("gauge");
    let description = n.description.trim();
    check_text("name", name, true, 100)?;
    check_text("unit", unit, false, 20)?;
    check_text("grp", grp, true, 40)?;
    check_text("description", description, false, 1000)?;
    check_kind(kind)?;
    let mut tx = st.pool.begin().await?;
    lock_definitions(&mut tx).await?;
    let tags = all_refs(&mut *tx).await?;
    if tags.iter().any(|t| t.key == key) {
        return Err(bad(format!("a tag with key {key:?} already exists")));
    }
    let expression = n.expression.trim();
    check_expression(expression, Some(key), &tags).map_err(problem_to_error)?;

    let id: Option<i32> = sqlx::query_scalar(
        "INSERT INTO tags (key, name, grp, address, fc, dtype, scale, unit, kind, enabled, verified,
            description, source, expression, user_modified)
         VALUES ($1,$2,$3,0,4,'u16',1,$4,$5,$6,false,$7,'virtual',$8,true)
         ON CONFLICT (key) DO NOTHING RETURNING id",
    )
    .bind(key)
    .bind(name)
    .bind(grp)
    .bind(unit)
    .bind(kind)
    .bind(n.enabled.unwrap_or(true))
    .bind(description)
    .bind(expression)
    .fetch_optional(&mut *tx)
    .await?;
    let id = id.ok_or_else(|| bad(format!("a tag with key {key:?} already exists")))?;
    tx.commit().await?;
    Ok(Json(fetch(&st.pool, &id.to_string()).await?))
}

#[derive(Debug, Deserialize)]
struct VirtualPatch {
    key: Option<String>,
    name: Option<String>,
    unit: Option<String>,
    grp: Option<String>,
    kind: Option<String>,
    expression: Option<String>,
    enabled: Option<bool>,
    description: Option<String>,
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> AppResult<Json<VirtualOut>> {
    let p: VirtualPatch = parse_body(body)?;
    let mut t = fetch(&st.pool, &id).await?.tag;
    if let Some(k) = &p.key {
        if k.trim() != t.key {
            return Err(bad(
                "the key of a virtual tag cannot be changed (other expressions and dashboards use it)",
            ));
        }
    }
    let trim = |v: Option<String>, dst: &mut String| {
        if let Some(v) = v {
            *dst = v.trim().to_string();
        }
    };
    trim(p.name, &mut t.name);
    trim(p.unit, &mut t.unit);
    trim(p.grp, &mut t.grp);
    trim(p.kind, &mut t.kind);
    trim(p.description, &mut t.description);
    check_text("name", &t.name, true, 100)?;
    check_text("unit", &t.unit, false, 20)?;
    check_text("grp", &t.grp, true, 40)?;
    check_text("description", &t.description, false, 1000)?;
    check_kind(&t.kind)?;
    if let Some(e) = p.enabled {
        t.enabled = e;
    }
    // The expression is only re-checked when it is given, so a tag whose input was deleted can
    // still be renamed or disabled.
    let mut tx = st.pool.begin().await?;
    lock_definitions(&mut tx).await?;
    if let Some(e) = p.expression {
        let e = e.trim().to_string();
        let tags = all_refs(&mut *tx).await?;
        check_expression(&e, Some(&t.key), &tags).map_err(problem_to_error)?;
        t.expression = Some(e);
    }
    sqlx::query(
        "UPDATE tags SET name=$2, unit=$3, grp=$4, kind=$5, description=$6, enabled=$7,
           expression=$8, user_modified=true
         WHERE id=$1 AND source='virtual'",
    )
    .bind(t.id)
    .bind(&t.name)
    .bind(&t.unit)
    .bind(&t.grp)
    .bind(&t.kind)
    .bind(&t.description)
    .bind(t.enabled)
    .bind(&t.expression)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(fetch(&st.pool, &t.id.to_string()).await?))
}

async fn remove(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Json<Value>> {
    let t = fetch(&st.pool, &id).await?.tag;
    if is_running(t.id) {
        return Err(bad(format!(
            "a backfill of {} is running; wait for it to finish",
            t.key
        )));
    }
    let mut tx = st.pool.begin().await?;
    lock_definitions(&mut tx).await?;
    let users: Vec<String> = all_refs(&mut *tx)
        .await?
        .into_iter()
        .filter(|o| o.source == "virtual" && o.id != t.id)
        .filter(|o| {
            o.expression
                .as_deref()
                .and_then(|s| Expr::parse(s).ok())
                .is_some_and(|e| e.refs().contains(&t.key))
        })
        .map(|o| o.key)
        .collect();
    if !users.is_empty() {
        return Err(bad(format!(
            "{} is used by {}; change or delete those first",
            t.key,
            users.join(", ")
        )));
    }
    // Samples have no FK and are kept until rollover; tag_latest cascades.
    sqlx::query("DELETE FROM tags WHERE id = $1 AND source = 'virtual'")
        .bind(t.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM settings WHERE key = $1")
        .bind(progress_key(t.id))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "id": t.id, "key": t.key })))
}

// ---------------------------------------------------------------------------------------------
// Preview / validation

#[derive(Debug, Deserialize)]
struct ValidateReq {
    expression: String,
    /// Key (or id) of the virtual tag being edited, for self-reference/cycle checks.
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    key: Option<String>,
}

async fn validate(State(st): State<AppState>, Json(body): Json<Value>) -> AppResult<Json<Value>> {
    let r: ValidateReq = parse_body(body)?;
    let tags = all_refs(&st.pool).await?;
    let self_key = match (&r.key, &r.id) {
        (Some(k), _) if !k.trim().is_empty() => Some(k.trim().to_string()),
        (_, Some(id)) => {
            let id = match id {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            };
            tags.iter()
                .find(|t| t.id.to_string() == id || t.key == id)
                .map(|t| t.key.clone())
        }
        _ => None,
    };
    let (expr, warnings) = match check_expression(&r.expression, self_key.as_deref(), &tags) {
        Ok(v) => v,
        Err(p) => {
            // Still report the references when the syntax is fine.
            let refs = Expr::parse(&r.expression)
                .map(|e| e.refs())
                .unwrap_or_default();
            return Ok(Json(json!({
                "ok": false,
                "error": p.message,
                "position": p.position,
                "refs": refs,
            })));
        }
    };
    let latest: HashMap<String, f64> = sqlx::query_as::<_, (String, f64)>(
        "SELECT t.key, l.value FROM tag_latest l JOIN tags t ON t.id = l.tag_id",
    )
    .fetch_all(&st.pool)
    .await?
    .into_iter()
    .collect();
    let (value, note) = match expr.eval(&|k| latest.get(k).copied()) {
        Ok(v) => (Some(v), None),
        Err(common::expr::EvalError::Stateful(_)) => (
            None,
            Some("stateful functions are n/a in preview".to_string()),
        ),
        Err(e) => (None, Some(e.to_string())),
    };
    Ok(Json(json!({
        "ok": true,
        "refs": expr.refs(),
        "value": value,
        "note": note,
        "warnings": warnings,
        "stateful": expr.is_stateful(),
    })))
}

// ---------------------------------------------------------------------------------------------
// Backfill

fn progress_key(id: i32) -> String {
    format!("virtual_backfill:{id}")
}

/// Tags with a backfill running in this process.
static RUNNING: LazyLock<Mutex<HashSet<i32>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Holds a tag's place in [`RUNNING`]; released on drop, even if the backfill task panics.
struct RunningGuard(i32);

impl RunningGuard {
    fn acquire(id: i32) -> Option<Self> {
        let mut r = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        r.insert(id).then_some(RunningGuard(id))
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        RUNNING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn is_running(id: i32) -> bool {
    RUNNING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&id)
}

#[derive(Debug, Deserialize)]
struct BackfillReq {
    from: Value,
    #[serde(default)]
    to: Option<Value>,
}

fn time_arg(v: &Value, now: DateTime<Utc>) -> AppResult<DateTime<Utc>> {
    match v {
        Value::String(s) => parse_time(s, now),
        Value::Number(n) => parse_time(&n.to_string(), now),
        _ => Err(bad("from/to must be a time string or epoch ms")),
    }
}

/// Window of history processed per step (one transaction, one progress update).
const WINDOW_HOURS: i64 = 6;

async fn start_backfill(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> AppResult<Json<Value>> {
    let r: BackfillReq = parse_body(body)?;
    let t = fetch(&st.pool, &id).await?.tag;
    let now = Utc::now();
    let from = time_arg(&r.from, now)?;
    let to = match &r.to {
        Some(v) => time_arg(v, now)?,
        None => now,
    }
    .min(now);
    // Stop before the newest committed poll: a poll in flight (ts after it) must not race the
    // delete/insert of the last window. That poll's own virtual values are already live.
    let last_poll: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT max(ts) FROM tag_latest")
        .fetch_one(&st.pool)
        .await?;
    let to = last_poll.map_or(to, |lp| to.min(lp));
    if from >= to {
        return Err(bad("from must be before to (and in the past)"));
    }
    let tags = all_refs(&st.pool).await?;
    let (expr, _) = check_expression(t.expression.as_deref().unwrap_or(""), Some(&t.key), &tags)
        .map_err(problem_to_error)?;
    if expr.refs().is_empty() {
        return Err(bad(
            "the expression references no tags, so there is no history to compute from",
        ));
    }
    let ids: HashMap<String, i32> = tags
        .iter()
        .filter(|x| expr.refs().contains(&x.key))
        .map(|x| (x.key.clone(), x.id))
        .collect();
    let Some(guard) = RunningGuard::acquire(t.id) else {
        return Err(bad("a backfill is already running for this tag"));
    };
    let started = json!({
        "state": "running", "from": from, "to": to, "progress": 0.0, "written": 0,
        "started_at": now,
    });
    common::settings::set(&st.pool, &progress_key(t.id), &started).await?;
    let pool = st.pool.clone();
    let tz = st.cfg.timezone;
    tokio::spawn(async move {
        let _guard = guard;
        let res = run_backfill(&pool, &t, &expr, &ids, from, to, tz).await;
        let status = match &res {
            Ok(n) => {
                tracing::info!(tag = %t.key, written = n, "virtual backfill done");
                json!({"state": "done", "from": from, "to": to, "progress": 1.0, "written": n,
                       "started_at": now, "finished_at": Utc::now()})
            }
            Err(e) => {
                tracing::warn!(tag = %t.key, "virtual backfill failed: {e:#}");
                let written = common::settings::get::<Value>(&pool, &progress_key(t.id))
                    .await
                    .ok()
                    .flatten()
                    .and_then(|v| v.get("written").cloned())
                    .unwrap_or(json!(0));
                json!({"state": "error", "from": from, "to": to, "error": format!("{e:#}"),
                       "written": written, "started_at": now, "finished_at": Utc::now()})
            }
        };
        if let Err(e) = common::settings::set(&pool, &progress_key(t.id), &status).await {
            tracing::warn!("writing backfill status failed: {e:#}");
        }
    });
    Ok(Json(json!({ "started": true, "from": from, "to": to })))
}

/// Recompute `t` over `[from, to)` from the raw samples of its references, replacing its stored
/// samples there, then re-materialize the aggregate tiers. Returns the number of samples written.
async fn run_backfill(
    pool: &PgPool,
    t: &Tag,
    expr: &Expr,
    ids: &HashMap<String, i32>,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    tz: chrono_tz::Tz,
) -> anyhow::Result<u64> {
    let key_of: HashMap<i32, &str> = ids.iter().map(|(k, v)| (*v, k.as_str())).collect();
    let id_list: Vec<i32> = ids.values().copied().collect();
    let mut state = vec![SlotState::default(); expr.slots.len()];
    if expr.is_pure_integral() {
        // Continue from the total stored just before the range.
        let before: Option<f64> = sqlx::query_scalar(
            "SELECT value FROM samples WHERE tag_id = $1 AND ts < $2 ORDER BY ts DESC LIMIT 1",
        )
        .bind(t.id)
        .bind(from)
        .fetch_optional(pool)
        .await?;
        state[0] = SlotState::with_acc(before.unwrap_or(0.0));
    }
    if expr.uses_day_avg() {
        // avg_today covers the whole local day: replay [midnight, from) first, unwritten.
        let midnight =
            from - Duration::milliseconds((secs_since_local_midnight(from, tz) * 1000.0) as i64);
        let rows: Vec<(DateTime<Utc>, i32, f64)> = sqlx::query_as(
            "SELECT ts, tag_id, value FROM samples
             WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3 ORDER BY ts",
        )
        .bind(&id_list)
        .bind(midnight)
        .bind(from)
        .fetch_all(pool)
        .await?;
        compute(expr, &mut state, &key_of, &rows, tz);
    }
    let total = (to - from).num_milliseconds().max(1) as f64;
    let mut written: u64 = 0;
    let mut last_value: Option<f64> = None;
    let mut w_start = from;
    while w_start < to {
        let w_end = (w_start + Duration::hours(WINDOW_HOURS)).min(to);
        let rows: Vec<(DateTime<Utc>, i32, f64)> = sqlx::query_as(
            "SELECT ts, tag_id, value FROM samples
             WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3 ORDER BY ts",
        )
        .bind(&id_list)
        .bind(w_start)
        .bind(w_end)
        .fetch_all(pool)
        .await?;
        let (ts_out, val_out) = compute(expr, &mut state, &key_of, &rows, tz);
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM samples WHERE tag_id = $1 AND ts >= $2 AND ts < $3")
            .bind(t.id)
            .bind(w_start)
            .bind(w_end)
            .execute(&mut *tx)
            .await?;
        if !ts_out.is_empty() {
            sqlx::query(
                "INSERT INTO samples (ts, tag_id, value)
                 SELECT x.t, $2, x.v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)",
            )
            .bind(&ts_out)
            .bind(t.id)
            .bind(&val_out)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        written += ts_out.len() as u64;
        if let Some(v) = val_out.last() {
            last_value = Some(*v);
        }
        w_start = w_end;
        let progress = ((w_start - from).num_milliseconds() as f64 / total).min(0.99);
        common::settings::set(
            pool,
            &progress_key(t.id),
            &json!({"state": "running", "from": from, "to": to, "progress": progress,
                    "written": written, "phase": "computing"}),
        )
        .await?;
    }
    if let (true, Some(last)) = (expr.is_pure_integral(), last_value) {
        // A total that continues after the range (live data) must stay continuous: shift the
        // recomputed range so it ends where the stored series goes on. Any step then sits at
        // `from` instead of at the live edge.
        let after: Option<f64> = sqlx::query_scalar(
            "SELECT value FROM samples WHERE tag_id = $1 AND ts >= $2 ORDER BY ts LIMIT 1",
        )
        .bind(t.id)
        .bind(to)
        .fetch_optional(pool)
        .await?;
        if let Some(after) = after {
            sqlx::query(
                "UPDATE samples SET value = value + $4 WHERE tag_id = $1 AND ts >= $2 AND ts < $3",
            )
            .bind(t.id)
            .bind(from)
            .bind(to)
            .bind(after - last)
            .execute(pool)
            .await?;
        }
    }
    common::settings::set(
        pool,
        &progress_key(t.id),
        &json!({"state": "running", "from": from, "to": to, "progress": 0.99,
                "written": written, "phase": "refreshing tiers"}),
    )
    .await?;
    let oldest_raw = tiering::oldest(pool, Tier::Raw)
        .await?
        .and_then(DateTime::<Utc>::from_timestamp_millis);
    if let Some((rf, rt)) = refresh_window(from, to, oldest_raw, Utc::now()) {
        refresh_tiers(pool, rf, rt).await?;
    }
    Ok(written)
}

/// Like `tiering::refresh_all`, but each tier's window is rounded inward to whole buckets and
/// tiers whose window holds no whole bucket are skipped (TimescaleDB rejects those with
/// "refresh window too small"; such a partial bucket at the live edge is the refresh policies' job).
async fn refresh_tiers(pool: &PgPool, from: DateTime<Utc>, to: DateTime<Utc>) -> sqlx::Result<()> {
    for t in &Tier::ALL[1..] {
        let Some((f, e)) = bucket_window(from, to, t.bucket_s()) else {
            continue;
        };
        let (table, _) = t.table();
        sqlx::query(&format!(
            "CALL refresh_continuous_aggregate('{table}', $1::timestamptz, $2::timestamptz)"
        ))
        .bind(f)
        .bind(e)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// `[from, to)` rounded inward to whole epoch-aligned buckets of `bucket_s`, or None if empty.
fn bucket_window(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    bucket_s: i64,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let b = bucket_s * 1000;
    let f = (from.timestamp_millis() + b - 1).div_euclid(b) * b;
    let e = to.timestamp_millis().div_euclid(b) * b;
    (f < e).then(|| {
        (
            DateTime::from_timestamp_millis(f).expect("in range"),
            DateTime::from_timestamp_millis(e).expect("in range"),
        )
    })
}

/// Evaluate `expr` at every distinct timestamp of `rows` (sorted by ts), carrying `state`.
/// The collector writes all tags of one poll with the same ts, so grouping by ts joins them.
fn compute(
    expr: &Expr,
    state: &mut [SlotState],
    key_of: &HashMap<i32, &str>,
    rows: &[(DateTime<Utc>, i32, f64)],
    tz: chrono_tz::Tz,
) -> (Vec<DateTime<Utc>>, Vec<f64>) {
    let (mut ts_out, mut val_out) = (Vec::new(), Vec::new());
    let mut vars: HashMap<&str, f64> = HashMap::new();
    let mut i = 0;
    while i < rows.len() {
        let ts = rows[i].0;
        vars.clear();
        while i < rows.len() && rows[i].0 == ts {
            if let Some(k) = key_of.get(&rows[i].1) {
                vars.insert(k, rows[i].2);
            }
            i += 1;
        }
        let get = |k: &str| vars.get(k).copied();
        let t_s = ts.timestamp_millis() as f64 / 1000.0;
        let day = local_day(ts, tz);
        let slots: Vec<Option<f64>> = state
            .iter_mut()
            .enumerate()
            .map(|(n, st)| {
                st.step(
                    expr.slots[n].func,
                    t_s,
                    day,
                    expr.eval_slot_arg(n, &get).ok(),
                )
            })
            .collect();
        if let Ok(v) = expr.eval_slots(&get, &slots) {
            ts_out.push(ts);
            val_out.push(v);
        }
    }
    (ts_out, val_out)
}

/// Range to re-materialize after rewriting `[from, to)`: widened to whole UTC days (so the 1d
/// tier's buckets are covered), but never before the oldest raw sample (refreshing a window
/// whose raw data was dropped would erase its aggregates) nor past `now` (the refresh policies
/// own the live edge).
fn refresh_window(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    oldest_raw: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let oldest = oldest_raw?;
    let day = Duration::days(1);
    let mut f = from.duration_trunc(day).ok()?;
    if f < oldest {
        f = from.max(oldest);
    }
    let t_floor = to.duration_trunc(day).ok()?;
    let t = if t_floor == to { to } else { t_floor + day }.min(now);
    (f < t).then_some((f, t))
}

async fn backfill_status(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    let t = fetch(&st.pool, &id).await?.tag;
    let v: Option<Value> = common::settings::get(&st.pool, &progress_key(t.id)).await?;
    let mut v = v.unwrap_or_else(|| json!({ "state": "idle" }));
    // A "running" record left behind by a restarted server.
    if v["state"] == "running" && !is_running(t.id) {
        v["state"] = json!("interrupted");
    }
    Ok(Json(v))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/virtuals", get(list).post(create))
        .route("/virtuals/validate", post(validate))
        .route("/virtuals/{id}", put(update).delete(remove).get(get_one))
        .route(
            "/virtuals/{id}/backfill",
            post(start_backfill).get(backfill_status),
        )
}

async fn get_one(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<VirtualOut>> {
    Ok(Json(fetch(&st.pool, &id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(id: i32, key: &str, expr: Option<&str>) -> TagRef {
        TagRef {
            id,
            key: key.into(),
            source: if expr.is_some() { "virtual" } else { "modbus" }.into(),
            expression: expr.map(str::to_string),
            enabled: key != "off",
        }
    }

    fn tags() -> Vec<TagRef> {
        vec![
            tr(1, "pv_power", None),
            tr(2, "ac_power", None),
            tr(3, "off", None),
            tr(10, "a", Some("pv_power * 2")),
            tr(11, "b", Some("a + 1")),
        ]
    }

    #[test]
    fn checks() {
        let t = tags();
        assert!(check_expression("pv_power * 0.1", Some("new"), &t).is_ok());
        let e = check_expression("pv_power + nope", Some("new"), &t).unwrap_err();
        assert_eq!(e.position, Some(11));
        assert!(e.message.contains("unknown tag 'nope'"));
        let e = check_expression("1 +", None, &t).unwrap_err();
        assert_eq!(e.position, Some(3));
        let e = check_expression("new * 2", Some("new"), &t).unwrap_err();
        assert!(e.message.contains("itself"));
        // a -> b -> a
        let e = check_expression("b * 2", Some("a"), &t).unwrap_err();
        assert_eq!(e.message, "reference cycle: a -> b -> a");
        // Changing b to depend on a is fine (a does not depend on b).
        assert!(check_expression("a * 3", Some("b"), &t).is_ok());
        let (_, w) = check_expression("off + off", Some("new"), &t).unwrap();
        assert_eq!(w.len(), 1);
        assert!(check_expression(&"1+".repeat(1500), None, &t).is_err());
    }

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000 + s, 0).unwrap()
    }

    #[test]
    fn compute_joins_on_ts_and_carries_state() {
        let expr = Expr::parse("integral(p) + 0 * q").unwrap();
        let key_of = HashMap::from([(1, "p"), (2, "q")]);
        let rows = vec![
            (at(0), 1, 1000.0),
            (at(0), 2, 5.0),
            (at(36), 1, 1000.0),
            (at(36), 2, 5.0),
            (at(72), 1, 1000.0), // q missing: no output
        ];
        let mut st = vec![SlotState::default(); 1];
        let (ts, v) = compute(&expr, &mut st, &key_of, &rows, chrono_tz::UTC);
        assert_eq!(ts, vec![at(0), at(36)]);
        assert_eq!(v, vec![0.0, 0.01]);
        // The integral kept accumulating at the ts where q was missing.
        assert!((st[0].acc - 0.02).abs() < 1e-12);
    }

    #[test]
    fn refresh_windows() {
        let d = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let now = d("2026-03-10T12:00:00Z");
        assert_eq!(
            refresh_window(
                d("2026-03-01T05:00:00Z"),
                d("2026-03-02T05:00:00Z"),
                Some(d("2026-01-01T00:00:00Z")),
                now
            ),
            Some((d("2026-03-01T00:00:00Z"), d("2026-03-03T00:00:00Z")))
        );
        // Clamped to the oldest raw sample and to now.
        assert_eq!(
            refresh_window(
                d("2026-03-01T05:00:00Z"),
                d("2026-03-10T11:00:00Z"),
                Some(d("2026-03-01T03:00:00Z")),
                now
            ),
            Some((d("2026-03-01T05:00:00Z"), now))
        );
        assert_eq!(
            refresh_window(d("2026-03-01T05:00:00Z"), now, None, now),
            None
        );
        assert_eq!(
            bucket_window(d("2026-03-01T05:00:30Z"), d("2026-03-01T07:10:00Z"), 3600),
            Some((d("2026-03-01T06:00:00Z"), d("2026-03-01T07:00:00Z")))
        );
        assert_eq!(
            bucket_window(d("2026-03-01T05:00:00Z"), d("2026-03-01T23:00:00Z"), 86400),
            None
        );
    }
}
