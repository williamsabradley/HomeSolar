mod support;

use serde_json::{json, Value};

fn widgets() -> Value {
    json!([
        {"id": "w1", "type": "line", "title": "Power", "tags": ["pv_power", "load_power"], "x": 0, "y": 0, "w": 6, "h": 4, "options": {"style": "area"}},
        {"id": "w2", "type": "gauge", "title": "PV", "tags": ["pv_power"], "x": 6, "y": 0, "w": 3, "h": 4, "options": {"max": 10000}},
        {"id": "w3", "type": "stat", "tags": ["load_power"], "x": 9, "y": 0, "w": 3, "h": 3}
    ])
}

fn ids(list: &Value) -> Vec<i64> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_i64().unwrap())
        .collect()
}

#[tokio::test]
async fn dashboard_crud_order_duplicate_export() {
    let Some(t) = support::setup().await else {
        return;
    };
    // Start from a known state (a later migration may seed a default dashboard).
    sqlx::query("DELETE FROM dashboards")
        .execute(&t.pool)
        .await
        .unwrap();

    // create: slug from title, defaults for widgets/options
    let (s, a) = t
        .call(
            "POST",
            "/api/dashboards",
            Some(json!({"title": "Solar & Grid"})),
        )
        .await;
    assert_eq!(s, 200, "{a}");
    assert_eq!(a["slug"], "solar-grid");
    assert_eq!(a["widgets"], json!([]));
    assert_eq!(a["options"], json!({}));
    assert!(a["created_at"].is_string() && a["updated_at"].is_string());
    let a_id = a["id"].as_i64().unwrap();

    // same title -> unique slug; widgets/options accepted on create
    let (s, b) = t
        .call(
            "POST",
            "/api/dashboards",
            Some(json!({"title": "Solar & Grid", "widgets": widgets(), "options": {"range": "7d", "refresh_s": 30}})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["slug"], "solar-grid-2");
    assert_eq!(b["widgets"].as_array().unwrap().len(), 3);
    // normalised: missing title/options filled in
    assert_eq!(b["widgets"][2]["title"], "");
    assert_eq!(b["widgets"][2]["options"], json!({}));
    assert!(b["position"].as_i64() > a["position"].as_i64());
    let b_id = b["id"].as_i64().unwrap();

    // reserved slugs are never generated
    let (s, c) = t
        .call("POST", "/api/dashboards", Some(json!({"title": "Order"})))
        .await;
    assert_eq!(s, 200, "{c}");
    assert_eq!(c["slug"], "order-page");
    let c_id = c["id"].as_i64().unwrap();

    // get by slug and by id; unknown -> 404
    let (s, g) = t.get("/api/dashboards/solar-grid-2").await;
    assert_eq!(s, 200, "{g}");
    assert_eq!(g["id"], b_id);
    assert_eq!(g["options"]["range"], "7d");
    let (s, g) = t.get(&format!("/api/dashboards/{a_id}")).await;
    assert_eq!(s, 200);
    assert_eq!(g["slug"], "solar-grid");
    assert_eq!(t.get("/api/dashboards/nope").await.0, 404);

    // update: rename keeps the slug, bumps updated_at
    let path = format!("/api/dashboards/{a_id}");
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let (s, u) = t
        .call("PUT", &path, Some(json!({"title": "  Production  "})))
        .await;
    assert_eq!(s, 200, "{u}");
    assert_eq!(u["title"], "Production");
    assert_eq!(u["slug"], "solar-grid");
    assert!(u["updated_at"].as_str().unwrap() > a["updated_at"].as_str().unwrap());
    let (s, u) = t
        .call(
            "PUT",
            &path,
            Some(json!({"widgets": widgets(), "options": {"range": {"from": 1, "to": 2}}})),
        )
        .await;
    assert_eq!(s, 200, "{u}");
    assert_eq!(u["widgets"][0]["tags"], json!(["pv_power", "load_power"]));
    assert_eq!(u["title"], "Production");
    let (s, u) = t
        .call("PUT", &path, Some(json!({"slug": "production"})))
        .await;
    assert_eq!(s, 200, "{u}");
    assert_eq!(u["slug"], "production");

    // validation errors
    for bad in [
        json!({"title": ""}),
        json!({"title": "   "}),
        json!({"title": 5}),
        json!({"title": "x".repeat(101)}),
        json!({"widgets": {}}),
        json!({"widgets": [1]}),
        json!({"widgets": [{"type": "line", "x": 0, "y": 0, "w": 1, "h": 1}]}),
        json!({"widgets": [{"id": "a", "x": 0, "y": 0, "w": 1, "h": 1}]}),
        json!({"widgets": [{"id": "a", "type": "line", "x": "1", "y": 0, "w": 1, "h": 1}]}),
        json!({"widgets": [{"id": "a", "type": "line", "x": 0, "y": 0, "w": 1}]}),
        json!({"widgets": [{"id": "a", "type": "line", "x": 0, "y": 0, "w": 0, "h": 1}]}),
        json!({"widgets": [{"id": "a", "type": "line", "x": 0, "y": 0, "w": 1, "h": 1, "tags": [1]}]}),
        json!({"options": []}),
        json!({"options": {"refresh_s": -1}}),
        json!({"options": {"range": 5}}),
        json!({"slug": "solar-grid-2"}),
        json!({"slug": "order"}),
        json!({"slug": "Bad Slug"}),
        json!([]),
    ] {
        let (s, e) = t.call("PUT", &path, Some(bad.clone())).await;
        assert_eq!(s, 400, "{bad} -> {e}");
        assert!(e["error"].is_string(), "{e}");
    }
    for bad in [
        json!({}),
        json!({"title": ""}),
        json!({"title": "x", "widgets": "no"}),
    ] {
        let (s, e) = t.call("POST", "/api/dashboards", Some(bad.clone())).await;
        assert_eq!(s, 400, "{bad} -> {e}");
    }
    // malformed JSON -> 400 with a JSON error
    let (s, e) = raw(&t, "POST", "/api/dashboards", "{nope").await;
    assert_eq!(s, 400);
    assert!(e["error"].is_string());
    assert_eq!(
        t.call("PUT", "/api/dashboards/999999", Some(json!({"title": "x"})))
            .await
            .0,
        404
    );

    // ordering
    let (_, list) = t.get("/api/dashboards").await;
    assert_eq!(ids(&list), vec![a_id, b_id, c_id]);
    let (s, list) = t
        .call(
            "PUT",
            "/api/dashboards/order",
            Some(json!([c_id, a_id, b_id])),
        )
        .await;
    assert_eq!(s, 200, "{list}");
    assert_eq!(ids(&list), vec![c_id, a_id, b_id]);
    // a partial list moves those first; the rest keep their order
    let (s, list) = t
        .call("PUT", "/api/dashboards/order", Some(json!([b_id])))
        .await;
    assert_eq!(s, 200);
    assert_eq!(ids(&list), vec![b_id, c_id, a_id]);
    let (_, list) = t.get("/api/dashboards").await;
    assert_eq!(ids(&list), vec![b_id, c_id, a_id]);
    let positions: Vec<i64> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["position"].as_i64().unwrap())
        .collect();
    assert_eq!(positions, vec![0, 1, 2]);
    for bad in [
        json!([999999]),
        json!([a_id, a_id]),
        json!({"ids": []}),
        json!(["x"]),
    ] {
        let (s, e) = t
            .call("PUT", "/api/dashboards/order", Some(bad.clone()))
            .await;
        assert_eq!(s, 400, "{bad} -> {e}");
    }

    // duplicate: copy of widgets/options, new slug, appended last
    let (s, d) = t
        .call("POST", &format!("/api/dashboards/{b_id}/duplicate"), None)
        .await;
    assert_eq!(s, 200, "{d}");
    assert_eq!(d["title"], "Solar & Grid (copy)");
    assert_eq!(d["slug"], "solar-grid-copy");
    assert_eq!(d["widgets"], b["widgets"]);
    assert_eq!(d["options"], b["options"]);
    let d_id = d["id"].as_i64().unwrap();
    let (_, list) = t.get("/api/dashboards").await;
    assert_eq!(*ids(&list).last().unwrap(), d_id);
    assert_eq!(
        t.call("POST", "/api/dashboards/999999/duplicate", None)
            .await
            .0,
        404
    );

    // export / import roundtrip
    let (s, ex) = t.get(&format!("/api/dashboards/{b_id}/export")).await;
    assert_eq!(s, 200, "{ex}");
    assert_eq!(ex["format"], "homesolar-dashboard");
    assert_eq!(ex["version"], 1);
    assert_eq!(ex["title"], "Solar & Grid");
    assert!(ex.get("id").is_none());
    let (s, im) = t
        .call("POST", "/api/dashboards/import", Some(ex.clone()))
        .await;
    assert_eq!(s, 200, "{im}");
    assert_ne!(im["id"], b["id"]);
    // exported slug taken -> derived from the title ("solar-grid" was freed by the slug change above)
    assert_eq!(im["slug"], "solar-grid");
    assert_eq!(im["title"], ex["title"]);
    assert_eq!(im["widgets"], ex["widgets"]);
    assert_eq!(im["options"], ex["options"]);
    // into an install where the slug is free, it is kept
    let mut ex2 = ex.clone();
    ex2["slug"] = json!("shared-board");
    let (s, im2) = t.call("POST", "/api/dashboards/import", Some(ex2)).await;
    assert_eq!(s, 200, "{im2}");
    assert_eq!(im2["slug"], "shared-board");
    for bad in [
        json!({"format": "other", "title": "x"}),
        json!({"format": "homesolar-dashboard", "version": 2, "title": "x"}),
        json!({"widgets": []}),
        json!({"title": "x", "widgets": [{"id": "a"}]}),
        json!([1, 2]),
    ] {
        let (s, e) = t
            .call("POST", "/api/dashboards/import", Some(bad.clone()))
            .await;
        assert_eq!(s, 400, "{bad} -> {e}");
    }
    assert_eq!(t.get("/api/dashboards/999999/export").await.0, 404);

    // delete
    let (s, r) = t
        .call("DELETE", &format!("/api/dashboards/{d_id}"), None)
        .await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["ok"], true);
    assert_eq!(
        t.call("DELETE", &format!("/api/dashboards/{d_id}"), None)
            .await
            .0,
        404
    );
    assert_eq!(t.get("/api/dashboards/solar-grid-copy").await.0, 404);
    let (_, list) = t.get("/api/dashboards").await;
    assert_eq!(list.as_array().unwrap().len(), 5);
}

async fn raw(t: &support::TestApp, method: &str, path: &str, body: &str) -> (u16, Value) {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("cookie", &t.cookie)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = t.app.clone().oneshot(req).await.unwrap();
    let status = res.status().as_u16();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
