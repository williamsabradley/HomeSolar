//! Protected API routes (all require login). Each unit owns one module.
use axum::Router;

use crate::AppState;

pub mod costs; // unit 15
pub mod dashboards; // unit 6
pub mod daynight; // unit 14
pub mod energy; // unit 5
pub mod events; // unit 10
pub mod forecast; // unit 13
pub mod live; // unit 8
pub mod registers; // unit 12
pub mod series; // unit 3
pub mod settings; // unit 2
pub mod storage; // unit 4
pub mod tags; // unit 2
pub mod trends; // unit 9
pub mod util;
pub mod virtuals; // unit 11

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(tags::router())
        .merge(settings::router())
        .merge(series::router())
        .merge(storage::router())
        .merge(energy::router())
        .merge(dashboards::router())
        .merge(live::router())
        .merge(trends::router())
        .merge(events::router())
        .merge(virtuals::router())
        .merge(registers::router())
        .merge(forecast::router())
        .merge(costs::router())
        .merge(daynight::router())
}
