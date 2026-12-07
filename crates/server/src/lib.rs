//! Library half of the server so integration tests can build the router.
pub mod auth;
pub mod costs;
pub mod daynight;
pub mod energy;
pub mod error;
pub mod events; // unit 10
pub mod forecast;
pub mod jobs;
pub mod retention;
pub mod routes;
pub mod state;
pub mod tiering;

pub use error::{AppError, AppResult};
pub use state::AppState;

use axum::{middleware, routing::get, Json, Router};
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

/// Build the full application router.
pub fn app(state: AppState) -> Router {
    let protected = routes::router().route_layer(middleware::from_fn_with_state(
        state.clone(),
        auth::require_auth,
    ));

    let api = Router::new()
        .route(
            "/health",
            get(|| async { Json(serde_json::json!({"ok": true})) }),
        )
        .nest("/auth", auth::router())
        .merge(protected);

    let web_dir = state.cfg.web_dir.clone();
    let spa = ServeDir::new(&web_dir).fallback(ServeFile::new(format!("{web_dir}/index.html")));

    Router::new()
        .nest("/api", api)
        .fallback_service(spa)
        .layer(middleware::from_fn(cache_headers))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Hashed bundles under /assets never change, so cache them for a year; everything else
/// (index.html, the SPA routes, the API) must be revalidated so a deploy shows up on reload.
async fn cache_headers(
    req: axum::extract::Request,
    next: middleware::Next,
) -> axum::response::Response {
    use axum::http::{header, HeaderValue};
    let immutable = req.uri().path().starts_with("/assets/");
    let mut res = next.run(req).await;
    let value = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    res.headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static(value));
    res
}
