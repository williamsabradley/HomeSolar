//! Background jobs started by the server. Each unit adds its own `spawn` call here.
use crate::AppState;

pub fn spawn_all(state: AppState) {
    crate::routes::storage::spawn_retention(state.clone());
    crate::routes::events::spawn_monitor(state);
}
