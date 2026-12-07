//! Unit 6 (dashboard builder). Foundation: list dashboards (for nav).
use axum::{extract::State, routing::get, Json, Router};
use serde::Serialize;

use crate::{AppResult, AppState};

#[derive(Serialize, sqlx::FromRow)]
pub struct Dashboard {
    pub id: i32,
    pub slug: String,
    pub title: String,
    pub position: i32,
    pub widgets: serde_json::Value,
    pub options: serde_json::Value,
}

async fn list(State(st): State<AppState>) -> AppResult<Json<Vec<Dashboard>>> {
    let rows = sqlx::query_as(
        "SELECT id, slug, title, position, widgets, options FROM dashboards ORDER BY position, id",
    )
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(rows))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/dashboards", get(list))
}
