//! Unit 4 (storage rollover). Stub.
use axum::Router;

use crate::AppState;

/// Background job: enforce the DB size cap. Implemented by unit 4.
pub fn spawn_retention(_state: AppState) {}

pub fn router() -> Router<AppState> {
    Router::new()
}
