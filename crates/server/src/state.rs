use std::sync::Arc;

use axum::extract::FromRef;
use axum_extra::extract::cookie::Key;
use common::Config;
use sqlx::PgPool;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub cfg: Arc<Config>,
    pub key: Key,
    /// Unit 8: shared broadcaster for `/api/live/ws` clients.
    pub live: Arc<crate::routes::live::LiveHub>,
}

impl AppState {
    pub fn new(pool: PgPool, cfg: Config) -> Self {
        let key = if cfg.session_secret.len() >= 64 {
            Key::from(cfg.session_secret.as_bytes())
        } else {
            if !cfg.session_secret.is_empty() {
                tracing::warn!("SESSION_SECRET shorter than 64 bytes; using a random key (sessions reset on restart)");
            }
            Key::generate()
        };
        Self {
            pool,
            cfg: Arc::new(cfg),
            key,
            live: Arc::default(),
        }
    }
}

impl FromRef<AppState> for Key {
    fn from_ref(s: &AppState) -> Key {
        s.key.clone()
    }
}
