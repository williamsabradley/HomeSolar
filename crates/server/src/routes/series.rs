//! Unit 3 (resolution tiers). Foundation: bucketed series straight from raw `samples`.
use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};

use super::util::{parse_time, resolve_tags};
use crate::{AppError, AppResult, AppState};

#[derive(Deserialize)]
pub struct SeriesQuery {
    /// Comma-separated tag ids or keys.
    pub tags: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Target max points per series (default 1000).
    pub points: Option<u32>,
}

#[derive(Serialize)]
pub struct Series {
    pub tag_id: i32,
    pub key: String,
    pub name: String,
    pub unit: String,
    /// [ts_ms, avg, min, max]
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
    let points = q.points.unwrap_or(1000).clamp(10, 20000) as i64;
    let tags = resolve_tags(&st.pool, &q.tags).await?;
    let bucket_s = ((to - from).num_seconds() / points).max(1);
    let ids: Vec<i32> = tags.iter().map(|t| t.id).collect();
    let rows: Vec<(i32, chrono::DateTime<chrono::Utc>, f64, f64, f64)> = sqlx::query_as(
        "SELECT tag_id, time_bucket(make_interval(secs => $4), ts) AS b, avg(value), min(value), max(value)
         FROM samples WHERE tag_id = ANY($1) AND ts >= $2 AND ts < $3 GROUP BY 1, 2 ORDER BY 1, 2",
    )
    .bind(&ids)
    .bind(from)
    .bind(to)
    .bind(bucket_s as f64)
    .fetch_all(&st.pool)
    .await?;
    let series = tags
        .into_iter()
        .map(|t| Series {
            points: rows
                .iter()
                .filter(|r| r.0 == t.id)
                .map(|r| (r.1.timestamp_millis(), r.2, r.3, r.4))
                .collect(),
            tag_id: t.id,
            key: t.key,
            name: t.name,
            unit: t.unit,
        })
        .collect();
    Ok(Json(SeriesResponse {
        tier: "raw".into(),
        bucket_s,
        from: from.timestamp_millis(),
        to: to.timestamp_millis(),
        series,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/series", get(series))
}
