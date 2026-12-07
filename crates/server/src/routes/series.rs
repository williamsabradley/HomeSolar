//! Unit 3 (resolution tiers): `/series` reads the finest sensible tier (raw samples or a
//! continuous aggregate, see `tiering.rs`) and re-buckets it to at most `points` points.
use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use super::util::{parse_time, resolve_tags};
use crate::tiering::{self, Tier};
use crate::{AppError, AppResult, AppState};

const DAY: i64 = 86_400;

#[derive(Deserialize)]
pub struct SeriesQuery {
    /// Comma-separated tag ids or keys.
    pub tags: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Target max points per series (default 1000).
    pub points: Option<u32>,
    /// Force a tier: raw | 1m | 15m | 1h | 1d (default: automatic).
    pub tier: Option<String>,
}

#[derive(Serialize)]
pub struct Series {
    pub tag_id: i32,
    pub key: String,
    pub name: String,
    pub unit: String,
    /// [ts_ms, avg, min, max]; for counter/daily/state tags the avg slot holds the bucket's
    /// last value instead of the mean.
    pub points: Vec<(i64, f64, f64, f64)>,
}

#[derive(Serialize)]
pub struct SeriesResponse {
    /// "raw" | "1m" | "15m" | "1h" | "1d"
    pub tier: String,
    pub bucket_s: i64,
    pub from: i64,
    pub to: i64,
    pub series: Vec<Series>,
}

async fn series(
    State(st): State<AppState>,
    Query(q): Query<SeriesQuery>,
) -> AppResult<Json<SeriesResponse>> {
    let now = chrono::Utc::now();
    let from = parse_time(q.from.as_deref().unwrap_or("now-24h"), now)?;
    let to = parse_time(q.to.as_deref().unwrap_or("now"), now)?;
    if to <= from {
        return Err(AppError::BadRequest("to must be after from".into()));
    }
    let forced = parse_tier(q.tier.as_deref())?;
    let points = q.points.unwrap_or(1000).clamp(10, 20000) as i64;
    let tags = resolve_tags(&st.pool, &q.tags).await?;
    let from_ms = from.timestamp_millis();

    let plan = choose_plan(&st.pool, from, to, points, forced).await?;
    let (source, tz) = bucket_source(&st, plan, from_ms).await?;

    let ids: Vec<i32> = tags.iter().map(|t| t.id).collect();
    let (table, col) = source.table();
    let (aggs, lower, lower_op) = source_aggs(source, from);
    let sql = format!(
        "SELECT tag_id, time_bucket(make_interval(secs => $4), {col}, $5) AS b, {aggs}
         FROM {table} WHERE tag_id = ANY($1) AND {col} {lower_op} $2 AND {col} < $3
         GROUP BY 1, 2 ORDER BY 1, 2"
    );
    let rows: Vec<(i32, chrono::DateTime<chrono::Utc>, f64, f64, f64, f64)> = sqlx::query_as(&sql)
        .bind(&ids)
        .bind(lower)
        .bind(to)
        .bind(plan.bucket_s as f64)
        .bind(tz)
        .fetch_all(&st.pool)
        .await?;
    let series = tags
        .into_iter()
        .map(|t| {
            let last = tiering::uses_last(&t.kind);
            Series {
                points: rows
                    .iter()
                    // An aggregate row straddling `from` may land in an output bucket that ends
                    // before `from` when bucket edges do not line up (local days); drop it.
                    .filter(|r| {
                        r.0 == t.id && r.1.timestamp_millis() + plan.bucket_s * 1000 > from_ms
                    })
                    .map(|r| {
                        (
                            r.1.timestamp_millis(),
                            if last { r.5 } else { r.2 },
                            r.3,
                            r.4,
                        )
                    })
                    .collect(),
                tag_id: t.id,
                key: t.key,
                name: t.name,
                unit: t.unit,
            }
        })
        .collect();
    Ok(Json(SeriesResponse {
        tier: plan.tier.name().into(),
        bucket_s: plan.bucket_s,
        from: from_ms,
        to: to.timestamp_millis(),
        series,
    }))
}

/// Parse an optional `tier` parameter: `None` for automatic (`auto`, empty or absent).
pub fn parse_tier(s: Option<&str>) -> AppResult<Option<Tier>> {
    match s.map(str::trim) {
        None | Some("") | Some("auto") => Ok(None),
        Some(s) => Tier::parse(s)
            .map(Some)
            .ok_or_else(|| AppError::BadRequest(format!("unknown tier {s:?}"))),
    }
}

/// Tier and output bucket for `[from, to)` with at most `points` points. Automatic choice: if
/// the chosen tier does not reach back to `from` (rolled out, or not materialized yet), use
/// another tier that does (see [`tiering::fallback_tier`]).
pub async fn choose_plan(
    pool: &sqlx::PgPool,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
    points: i64,
    forced: Option<Tier>,
) -> AppResult<tiering::Plan> {
    let span_s = (to - from).num_seconds().max(1);
    let from_ms = from.timestamp_millis();
    let mut plan = tiering::plan(span_s, points, forced);
    if forced.is_none() {
        let base = tiering::oldest(pool, plan.tier).await?;
        if base.is_none_or(|b| b > from_ms) {
            let mut oldest = vec![(plan.tier, base)];
            for t in Tier::ALL.into_iter().filter(|t| *t != plan.tier) {
                oldest.push((t, tiering::oldest(pool, t).await?));
            }
            let t = tiering::fallback_tier(plan.tier, from_ms, &oldest);
            if t != plan.tier {
                plan = tiering::with_tier(plan, t);
            }
        }
    }
    Ok(plan)
}

/// Source tier to read and the time zone for `time_bucket`'s origin.
///
/// Day-sized output buckets are aligned to local midnight (TZ). The aggregates are UTC
/// aligned, so for the 1d tier read hourly rows while they still cover the range. Once only
/// samples_1d has the range, its UTC days cannot be split into local days: keep UTC buckets
/// rather than mislabel them (the response `tier` stays "1d" either way).
pub async fn bucket_source(
    st: &AppState,
    plan: tiering::Plan,
    from_ms: i64,
) -> AppResult<(Tier, &'static str)> {
    let day_sized = plan.bucket_s >= DAY;
    let mut source = plan.tier;
    if day_sized && source == Tier::D1 {
        let h = tiering::oldest(&st.pool, Tier::H1).await?;
        let d = tiering::oldest(&st.pool, Tier::D1).await?;
        if let Some(h) = h {
            if h <= from_ms || d.is_none_or(|d| h < d + DAY * 1000) {
                source = Tier::H1;
            }
        }
    }
    let tz = if day_sized && source != Tier::D1 {
        st.cfg.timezone.name()
    } else {
        "UTC"
    };
    Ok((source, tz))
}

/// Aggregate expressions `avg, min, max, last` over rows of `source`, the lower time bound and
/// its comparison operator. Aggregate rows straddling `from` are included.
pub fn source_aggs(
    source: Tier,
    from: chrono::DateTime<chrono::Utc>,
) -> (&'static str, chrono::DateTime<chrono::Utc>, &'static str) {
    if source == Tier::Raw {
        (
            "avg(value), min(value), max(value), last(value, ts)",
            from,
            ">=",
        )
    } else {
        (
            "(sum(avg * count) / sum(count))::float8, min(min), max(max), last(last, bucket)",
            from - chrono::Duration::seconds(source.bucket_s()),
            ">",
        )
    }
}

async fn tiers(State(st): State<AppState>) -> AppResult<Json<Vec<tiering::TierInfo>>> {
    Ok(Json(tiering::extents(&st.pool).await?))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/series", get(series))
        .route("/series/tiers", get(tiers))
}
