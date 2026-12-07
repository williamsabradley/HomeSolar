//! Integration-test harness: creates a fresh database per test on the server in `DATABASE_URL`
//! (run via `make test-rust`), migrates + seeds it, and returns an in-process router.
#![allow(dead_code)]
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    Router,
};
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;

/// Throwaway login used only by tests.
pub const TEST_USER: &str = "admin";
pub const TEST_PASSWORD: &str = "test-password";

pub struct TestApp {
    pub app: Router,
    pub pool: PgPool,
    pub cookie: String,
}

/// Returns None (test is skipped) when DATABASE_URL is not set.
pub async fn setup() -> Option<TestApp> {
    let base = std::env::var("DATABASE_URL").ok()?;
    let (server, _) = base.rsplit_once('/').expect("DATABASE_URL has a db name");
    let db = format!("hs_t_{}", rand::random::<u32>());
    let admin = PgPool::connect(&base).await.expect("connect admin db");
    sqlx::query(&format!("CREATE DATABASE {db}"))
        .execute(&admin)
        .await
        .unwrap();
    let url = format!("{server}/{db}");
    let pool = common::db::connect(&url, 5).await.unwrap();
    common::db::migrate(&pool).await.unwrap();
    common::db::seed_tags(
        &pool,
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../registers.yaml"),
    )
    .await
    .unwrap();
    let mut cfg = common::Config::from_env();
    cfg.database_url = url;
    cfg.web_dir = std::env::temp_dir().display().to_string();
    common::settings::seed_defaults(&pool, &cfg).await.unwrap();
    server::auth::ensure_admin(&pool, TEST_USER, TEST_PASSWORD)
        .await
        .unwrap();
    let state = server::AppState::new(pool.clone(), cfg);
    let app = server::app(state);
    let mut t = TestApp {
        app,
        pool,
        cookie: String::new(),
    };
    t.login().await;
    Some(t)
}

impl TestApp {
    async fn login(&mut self) {
        let res = self
            .app
            .clone()
            .oneshot(
                Request::post("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        format!(r#"{{"username":"{TEST_USER}","password":"{TEST_PASSWORD}"}}"#),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let c = res
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap();
        self.cookie = c.split(';').next().unwrap().to_string();
    }

    /// Send an authenticated request; returns (status, JSON body or Null).
    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, &self.cookie);
        if body.is_some() {
            req = req.header(header::CONTENT_TYPE, "application/json");
        }
        let req = req
            .body(
                body.map(|b| Body::from(b.to_string()))
                    .unwrap_or_else(Body::empty),
            )
            .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 16 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.call("GET", path, None).await
    }

    /// Insert synthetic samples: `points` values every `step_s` seconds ending now.
    pub async fn insert_samples(
        &self,
        tag_key: &str,
        points: i64,
        step_s: i64,
        f: impl Fn(i64) -> f64,
    ) {
        let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
            .bind(tag_key)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let now = chrono::Utc::now();
        let ts: Vec<_> = (0..points)
            .map(|i| now - chrono::Duration::seconds((points - i) * step_s))
            .collect();
        let vals: Vec<f64> = (0..points).map(&f).collect();
        sqlx::query("INSERT INTO samples (ts, tag_id, value) SELECT t, $2, v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)")
            .bind(&ts)
            .bind(id)
            .bind(&vals)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}
