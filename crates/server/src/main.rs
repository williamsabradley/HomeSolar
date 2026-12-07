//! HomeSolar web server: REST/WebSocket API (axum) + static SPA + background jobs.
use std::net::SocketAddr;

use common::Config;
use server::{app, auth, jobs, AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::init_tracing();
    let cfg = Config::from_env();
    anyhow::ensure!(
        !cfg.admin_password.is_empty(),
        "ADMIN_PASSWORD is not set: put ADMIN_USER/ADMIN_PASSWORD in the env file (never in git)"
    );
    let pool = common::db::connect(&cfg.database_url, 16).await?;
    common::db::migrate(&pool).await?;
    let n = common::db::seed_tags(&pool, &cfg.registers_file).await?;
    tracing::info!("seeded {n} register definitions");
    common::settings::seed_defaults(&pool, &cfg).await?;
    auth::ensure_admin(&pool, &cfg.admin_user, &cfg.admin_password).await?;

    let state = AppState::new(pool, cfg.clone());
    jobs::spawn_all(state.clone());

    let addr = SocketAddr::from(([0, 0, 0, 0], cfg.http_port));
    tracing::info!("listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app(state))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}
