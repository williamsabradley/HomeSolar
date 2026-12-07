//! Unit 8 (live view). Foundation: latest value per tag.
use axum::{extract::State, routing::get, Json, Router};
use serde::Serialize;

use crate::{AppResult, AppState};

#[derive(Serialize, sqlx::FromRow)]
pub struct Latest {
    pub tag_id: i32,
    pub key: String,
    pub name: String,
    pub unit: String,
    pub ts: chrono::DateTime<chrono::Utc>,
    pub value: f64,
}

pub async fn fetch_latest(pool: &sqlx::PgPool) -> sqlx::Result<Vec<Latest>> {
    sqlx::query_as(
        "SELECT l.tag_id, t.key, t.name, t.unit, l.ts, l.value FROM tag_latest l JOIN tags t ON t.id = l.tag_id ORDER BY t.grp, t.address",
    )
    .fetch_all(pool)
    .await
}

async fn latest(State(st): State<AppState>) -> AppResult<Json<Vec<Latest>>> {
    Ok(Json(fetch_latest(&st.pool).await?))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/live/latest", get(latest))
}
