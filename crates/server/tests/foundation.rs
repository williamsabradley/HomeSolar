mod support;

use axum::{body::Body, http::Request};
use tower::ServiceExt;

#[tokio::test]
async fn auth_and_basic_routes() {
    let Some(t) = support::setup().await else {
        return;
    };
    // unauthenticated is rejected
    let res = t
        .app
        .clone()
        .oneshot(Request::get("/api/tags").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), 401);

    let (s, tags) = t.get("/api/tags").await;
    assert_eq!(s, 200);
    assert!(tags.as_array().unwrap().len() >= 24);

    t.insert_samples("pv_power", 120, 30, |i| i as f64).await;
    let (s, body) = t
        .get("/api/series?tags=pv_power&from=now-1h&points=60")
        .await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["series"][0]["key"], "pv_power");
    assert!(!body["series"][0]["points"].as_array().unwrap().is_empty());
}
