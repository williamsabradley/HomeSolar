//! Shared code for the HomeSolar collector and server.
pub mod config;
pub mod db;
pub mod expr;
pub mod registers;
pub mod settings;
pub mod verify; // unit 12

pub use config::Config;

/// Initialise tracing from `RUST_LOG` (default `info`).
pub fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,sqlx=error"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}
