//! Unit 2 (register catalog). Foundation: list tags.
use axum::{extract::State, routing::get, Json, Router};
use common::registers::{Tag, TAG_COLUMNS};

use crate::{AppResult, AppState};

async fn list(State(st): State<AppState>) -> AppResult<Json<Vec<Tag>>> {
    let tags = sqlx::query_as(&format!(
        "SELECT {TAG_COLUMNS} FROM tags ORDER BY grp, address"
    ))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(tags))
}

pub fn router() -> Router<AppState> {
    Router::new().route("/tags", get(list))
}
