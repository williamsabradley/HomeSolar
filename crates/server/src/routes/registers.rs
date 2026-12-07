//! Unit 12: register verification through the collector.
//!
//! The inverter's Modbus TCP gateway accepts a single client, which the collector holds, so
//! every on-demand device read is queued in `device_requests` and executed by the collector
//! between polls (see `crates/collector/src/requests.rs`). This module enqueues requests,
//! reports their status, and summarises the per-tag results stored in `tags.last_test_*`.
use std::time::Duration;

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use common::registers::Tag;
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;

use super::tags::parse_body;
use crate::{AppError, AppResult, AppState};

/// A request still pending after this long means the collector is not picking requests up.
pub const STALE_SECS: i64 = 120;

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

/// Queue a device request for the collector; returns its id.
pub async fn enqueue(pool: &PgPool, kind: &str, params: &Value) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO device_requests (kind, params) VALUES ($1, $2) RETURNING id",
    )
    .bind(kind)
    .bind(params)
    .fetch_one(pool)
    .await?)
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct DeviceRequest {
    pub id: i64,
    pub kind: String,
    pub params: Value,
    pub status: String,
    pub result: Option<Value>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// Fetch a request. A request pending for more than [`STALE_SECS`] is failed with
/// "collector not responding" (so the collector will not run it late either).
pub async fn load(pool: &PgPool, id: i64) -> AppResult<DeviceRequest> {
    sqlx::query(
        "UPDATE device_requests SET status = 'error', finished_at = now(),
                result = jsonb_build_object('error',
                  'collector not responding: the request was not picked up within 2 minutes; is the collector running?')
          WHERE id = $1 AND status = 'pending' AND created_at < now() - make_interval(secs => $2)",
    )
    .bind(id)
    .bind(STALE_SECS as f64)
    .execute(pool)
    .await?;
    sqlx::query_as(
        "SELECT id, kind, params, status, result, created_at, started_at, finished_at
           FROM device_requests WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)
}

/// Wait up to `timeout` for request `id` to finish. Returns the request in whatever state it
/// reached; a request still pending at the deadline is cancelled so the collector skips it.
pub async fn wait(pool: &PgPool, id: i64, timeout: Duration) -> AppResult<DeviceRequest> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let r = load(pool, id).await?;
        if r.status == "done" || r.status == "error" {
            return Ok(r);
        }
        if tokio::time::Instant::now() >= deadline {
            sqlx::query(
                "UPDATE device_requests SET status = 'error', finished_at = now(),
                        result = jsonb_build_object('error', 'cancelled: the caller stopped waiting')
                  WHERE id = $1 AND status = 'pending'",
            )
            .bind(id)
            .execute(pool)
            .await?;
            return load(pool, id).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// True if the collector wrote its status recently: within 60 s, or two poll intervals plus
/// 10 s for long intervals.
pub async fn collector_alive(pool: &PgPool) -> AppResult<bool> {
    let interval: Option<f64> = sqlx::query_scalar(
        "SELECT (value->>'poll_interval_s')::float8 FROM settings WHERE key = 'modbus'",
    )
    .fetch_optional(pool)
    .await?
    .flatten();
    let window = (interval.unwrap_or(5.0) * 2.0 + 10.0).max(60.0);
    // A collector busy with a long request (e.g. verify) does not write its status meanwhile,
    // but a recently started running request proves it is alive.
    let alive: Option<bool> = sqlx::query_scalar(
        "SELECT updated_at > now() - make_interval(secs => $1)
                OR EXISTS (SELECT 1 FROM device_requests WHERE status = 'running'
                             AND started_at > now() - interval '10 minutes')
           FROM settings WHERE key = 'collector_status'",
    )
    .bind(window)
    .fetch_optional(pool)
    .await?;
    Ok(alive.unwrap_or(false))
}

async fn start_verify(State(st): State<AppState>) -> AppResult<Json<Value>> {
    let id = enqueue(&st.pool, "verify", &json!({})).await?;
    Ok(Json(json!({ "request_id": id })))
}

async fn start_scan(State(st): State<AppState>, Json(body): Json<Value>) -> AppResult<Json<Value>> {
    #[derive(serde::Deserialize)]
    struct Scan {
        fc: Option<i64>,
        start: i64,
        count: Option<i64>,
    }
    let s: Scan = parse_body(body)?;
    let fc = s.fc.unwrap_or(4);
    if fc != 3 && fc != 4 {
        return Err(bad("fc must be 3 (holding) or 4 (input)"));
    }
    let count = s.count.unwrap_or(125);
    if !(1..=125).contains(&count) {
        return Err(bad("count must be 1..125"));
    }
    if s.start < 0 || s.start + count > 65536 {
        return Err(bad(
            "start must be 0..65535 and start + count at most 65536",
        ));
    }
    let params = json!({ "fc": fc, "start": s.start, "count": count });
    let id = enqueue(&st.pool, "scan", &params).await?;
    Ok(Json(json!({ "request_id": id })))
}

async fn get_request(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> AppResult<Json<DeviceRequest>> {
    Ok(Json(load(&st.pool, id).await?))
}

/// A modbus tag with its last verification result.
#[derive(Debug, Serialize, sqlx::FromRow)]
struct TagTestRow {
    id: i32,
    key: String,
    name: String,
    grp: String,
    address: i32,
    fc: i16,
    dtype: String,
    scale: f64,
    unit: String,
    kind: String,
    enabled: bool,
    verified: bool,
    last_test_at: Option<DateTime<Utc>>,
    last_test_ok: Option<bool>,
    last_test_raw: Option<Vec<i32>>,
    last_test_value: Option<f64>,
    last_test_error: Option<String>,
    #[sqlx(skip)]
    warnings: Vec<String>,
}

impl TagTestRow {
    fn compute_warnings(&mut self) {
        if self.last_test_ok != Some(true) {
            return;
        }
        let words: Vec<u16> = self
            .last_test_raw
            .iter()
            .flatten()
            .map(|&w| w as u16)
            .collect();
        let tag = Tag {
            id: self.id,
            key: self.key.clone(),
            name: self.name.clone(),
            grp: self.grp.clone(),
            address: self.address,
            fc: self.fc,
            dtype: self.dtype.clone(),
            scale: self.scale,
            unit: self.unit.clone(),
            kind: self.kind.clone(),
            enabled: self.enabled,
            verified: self.verified,
            description: String::new(),
            source: "modbus".into(),
            expression: None,
        };
        self.warnings = common::verify::warnings(&tag, &words, self.last_test_value);
    }
}

/// `GET /registers/verify`: latest per-tag results plus a summary.
async fn verify_results(State(st): State<AppState>) -> AppResult<Json<Value>> {
    let mut rows: Vec<TagTestRow> = sqlx::query_as(
        "SELECT id, key, name, grp, address, fc, dtype, scale, unit, kind, enabled, verified,
                last_test_at, last_test_ok, last_test_raw, last_test_value, last_test_error
           FROM tags WHERE source = 'modbus' ORDER BY fc, address, key",
    )
    .fetch_all(&st.pool)
    .await?;
    for r in &mut rows {
        r.compute_warnings();
    }
    let ok = rows.iter().filter(|r| r.last_test_ok == Some(true)).count();
    let failed = rows
        .iter()
        .filter(|r| r.last_test_ok == Some(false))
        .count();
    let failed_enabled = rows
        .iter()
        .filter(|r| r.enabled && r.last_test_ok == Some(false))
        .count();
    let untested = rows.iter().filter(|r| r.last_test_ok.is_none()).count();
    let warnings = rows.iter().filter(|r| !r.warnings.is_empty()).count();
    let tested_at = rows.iter().filter_map(|r| r.last_test_at).max();
    let last: Option<DeviceRequest> = sqlx::query_as(
        "SELECT id, kind, params, status, NULL::jsonb AS result, created_at, started_at, finished_at
           FROM device_requests WHERE kind = 'verify' ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&st.pool)
    .await?;
    // Whether the latest finished verify ran against the simulator.
    let simulated: Option<bool> = sqlx::query_scalar(
        "SELECT (result->>'simulated')::bool FROM device_requests
          WHERE kind = 'verify' AND result ? 'simulated' ORDER BY id DESC LIMIT 1",
    )
    .fetch_optional(&st.pool)
    .await?
    .flatten();
    Ok(Json(json!({
        "summary": {
            "total": rows.len(),
            "ok": ok,
            "failed": failed,
            "failed_enabled": failed_enabled,
            "untested": untested,
            "warnings": warnings,
            "tested_at": tested_at,
            "simulated": simulated,
        },
        "last_request": last,
        "tags": rows,
    })))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/registers/verify", get(verify_results).post(start_verify))
        .route("/registers/scan", post(start_scan))
        .route("/registers/requests/{id}", get(get_request))
}
