//! Single-admin login with argon2 password hash and a signed session cookie.
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::cookie::{Cookie, SameSite, SignedCookieJar};
use serde::Deserialize;
use sqlx::PgPool;

use crate::{AppError, AppResult, AppState};

pub const COOKIE: &str = "hs_session";
const SESSION_DAYS: i64 = 30;

/// Create the admin user, or reset its password if it differs from the configured one.
pub async fn ensure_admin(pool: &PgPool, user: &str, password: &str) -> anyhow::Result<()> {
    let existing: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE username = $1")
            .bind(user)
            .fetch_optional(pool)
            .await?;
    if let Some(h) = &existing {
        if verify(password, h) {
            return Ok(());
        }
    }
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map_err(|e| anyhow::anyhow!("hash: {e}"))?
        .to_string();
    sqlx::query(
        "INSERT INTO users (username, password_hash) VALUES ($1, $2)
         ON CONFLICT (username) DO UPDATE SET password_hash = EXCLUDED.password_hash",
    )
    .bind(user)
    .bind(hash)
    .execute(pool)
    .await?;
    tracing::info!("admin user {user:?} provisioned");
    Ok(())
}

fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|h| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        })
        .unwrap_or(false)
}

/// Returns the logged-in username from the signed cookie, if valid and unexpired.
pub fn session_user(jar: &SignedCookieJar) -> Option<String> {
    let c = jar.get(COOKIE)?;
    let (user, exp) = c.value().rsplit_once('|')?;
    let exp: i64 = exp.parse().ok()?;
    (exp > chrono::Utc::now().timestamp()).then(|| user.to_string())
}

pub async fn require_auth(
    jar: SignedCookieJar,
    req: Request,
    next: Next,
) -> Result<Response, AppError> {
    if session_user(&jar).is_none() {
        return Err(AppError::Unauthorized);
    }
    Ok(next.run(req).await)
}

#[derive(Deserialize)]
struct Login {
    username: String,
    password: String,
}

async fn login(
    State(st): State<AppState>,
    jar: SignedCookieJar,
    Json(body): Json<Login>,
) -> AppResult<(SignedCookieJar, Json<serde_json::Value>)> {
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE username = $1")
            .bind(&body.username)
            .fetch_optional(&st.pool)
            .await?;
    match hash {
        Some(h) if verify(&body.password, &h) => {
            let exp = chrono::Utc::now().timestamp() + SESSION_DAYS * 86400;
            let cookie = Cookie::build((COOKIE, format!("{}|{}", body.username, exp)))
                .path("/")
                .http_only(true)
                .same_site(SameSite::Lax)
                .max_age(time_days(SESSION_DAYS))
                .build();
            Ok((
                jar.add(cookie),
                Json(serde_json::json!({ "username": body.username })),
            ))
        }
        _ => {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            Err(AppError::Unauthorized)
        }
    }
}

fn time_days(d: i64) -> time::Duration {
    time::Duration::days(d)
}

async fn logout(jar: SignedCookieJar) -> (SignedCookieJar, Json<serde_json::Value>) {
    (
        jar.remove(Cookie::build(COOKIE).path("/")),
        Json(serde_json::json!({ "ok": true })),
    )
}

async fn me(jar: SignedCookieJar) -> AppResult<Json<serde_json::Value>> {
    let user = session_user(&jar).ok_or(AppError::Unauthorized)?;
    Ok(Json(serde_json::json!({ "username": user })))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/me", get(me))
}
