//! Unit 4 (storage): database size, per-tier usage, the size cap and the rollover job.
use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use common::settings::{self, StorageSettings};
use serde::Serialize;
use serde_json::Value;

use super::tags::parse_body;
use crate::retention::{self, RolloverSummary, TableInfo};
use crate::{AppError, AppResult, AppState};

/// Allowed range for the cap, in GB.
pub const MIN_DB_GB: f64 = 0.05;
pub const MAX_DB_GB: f64 = 10000.0;

/// Background job: enforce the DB size cap (first check after ~1 min, then every 10 min).
pub fn spawn_retention(state: AppState) {
    retention::spawn(state.pool.clone(), state.cfg.max_db_gb);
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/storage", get(get_storage).put(put_storage))
        .route("/storage/rollover", post(run_rollover))
}

#[derive(Serialize)]
struct StorageInfo {
    max_db_gb: f64,
    /// Rollover brings the database down to this fraction of the cap.
    target_fraction: f64,
    total_bytes: i64,
    tables: Vec<TableInfo>,
    last_check: Option<DateTime<Utc>>,
    /// Outcome of the last check by the job or a manual run.
    last_message: Option<String>,
    /// Still over the cap after the last check (data inside the keep windows, raise the cap).
    over_cap: bool,
    last_rollover: Option<RolloverSummary>,
}

async fn get_storage(State(st): State<AppState>) -> AppResult<Json<StorageInfo>> {
    let max_db_gb = retention::cap_gb(&st.pool, st.cfg.max_db_gb).await?;
    let total_bytes = retention::db_size(&st.pool).await?;
    let tiers = retention::discover(&st.pool).await?;
    let tables = retention::table_info(&st.pool, &tiers).await?;
    let status = retention::status(&st.pool).await?;
    Ok(Json(StorageInfo {
        max_db_gb,
        target_fraction: retention::TARGET_FRACTION,
        total_bytes,
        tables,
        last_check: status.last_check,
        last_message: status.last_message,
        over_cap: status.over_cap,
        last_rollover: status.last_rollover,
    }))
}

async fn put_storage(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<StorageSettings>> {
    let s: StorageSettings = parse_body(body)?;
    if !s.max_db_gb.is_finite() || !(MIN_DB_GB..=MAX_DB_GB).contains(&s.max_db_gb) {
        return Err(AppError::BadRequest(format!(
            "max_db_gb must be {MIN_DB_GB}..{MAX_DB_GB}"
        )));
    }
    settings::set(&st.pool, settings::STORAGE, &s).await?;
    Ok(Json(s))
}

/// Runs the rollover now (it still only drops data when the database is over the cap).
/// A failure part-way is still recorded (events and `storage_status`) before the 500.
/// Returns the summary, which includes `dropped_chunks`.
async fn run_rollover(State(st): State<AppState>) -> AppResult<Json<RolloverSummary>> {
    let cap = retention::cap_gb(&st.pool, st.cfg.max_db_gb).await?;
    Ok(Json(retention::run(&st.pool, cap).await?))
}
