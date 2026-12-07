//! Unit 2 (settings). Foundation: get/put modbus settings, collector status.
use axum::{extract::State, routing::get, Json, Router};
use common::settings::{self, ModbusSettings};

use crate::{AppError, AppResult, AppState};

async fn get_modbus(State(st): State<AppState>) -> AppResult<Json<Option<ModbusSettings>>> {
    Ok(Json(settings::get(&st.pool, settings::MODBUS).await?))
}

async fn put_modbus(
    State(st): State<AppState>,
    Json(body): Json<ModbusSettings>,
) -> AppResult<Json<ModbusSettings>> {
    if !(1.0..=3600.0).contains(&body.poll_interval_s) {
        return Err(AppError::BadRequest(
            "poll_interval_s must be 1..3600".into(),
        ));
    }
    settings::set(&st.pool, settings::MODBUS, &body).await?;
    Ok(Json(body))
}

async fn collector_status(
    State(st): State<AppState>,
) -> AppResult<Json<Option<serde_json::Value>>> {
    Ok(Json(
        settings::get(&st.pool, settings::COLLECTOR_STATUS).await?,
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings/modbus", get(get_modbus).put(put_modbus))
        .route("/collector/status", get(collector_status))
}
