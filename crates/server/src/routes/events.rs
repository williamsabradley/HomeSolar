//! Unit 10 (status, faults & events). Stub.
use axum::Router;

use crate::AppState;

/// Background job: watch status/fault/derating tags and log events. Implemented by unit 10.
pub fn spawn_monitor(_state: AppState) {}

pub fn router() -> Router<AppState> {
    Router::new()
}
