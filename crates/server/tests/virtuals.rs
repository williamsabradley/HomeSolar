mod support;

use chrono::{DateTime, Duration, SubsecRound, Utc};
use serde_json::{json, Value};

async fn tag_id(t: &support::TestApp, key: &str) -> i32 {
    sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
        .bind(key)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

/// Insert `vals` for `key` at the given timestamps.
async fn insert(t: &support::TestApp, key: &str, ts: &[DateTime<Utc>], vals: &[f64]) {
    let id = tag_id(t, key).await;
    sqlx::query(
        "INSERT INTO samples (ts, tag_id, value) SELECT x.t, $2, x.v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)",
    )
    .bind(ts)
    .bind(id)
    .bind(vals)
    .execute(&t.pool)
    .await
    .unwrap();
}

async fn wait_backfill(t: &support::TestApp, key: &str) -> Value {
    for _ in 0..300 {
        let (s, b) = t.get(&format!("/api/virtuals/{key}/backfill")).await;
        assert_eq!(s, 200, "{b}");
        if b["state"] != "running" {
            return b;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("backfill of {key} did not finish");
}

#[tokio::test]
async fn virtual_crud_and_validation() {
    let Some(t) = support::setup().await else {
        return;
    };

    // Seeded defaults.
    let (s, list) = t.get("/api/virtuals").await;
    assert_eq!(s, 200, "{list}");
    let keys: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["key"].as_str().unwrap())
        .collect();
    for k in [
        "self_consumption_w",
        "net_grid_power",
        "inverter_efficiency",
    ] {
        assert!(keys.contains(&k), "{keys:?}");
    }
    assert!(list
        .as_array()
        .unwrap()
        .iter()
        .all(|v| v["source"] == "virtual"));

    // Create.
    let (s, b) = t
        .call(
            "POST",
            "/api/virtuals",
            Some(json!({"key":"pv_kw","name":"PV kW","unit":"kW","expression":"pv_power * 0.001"})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["source"], "virtual");
    assert_eq!(b["grp"], "virtual");
    assert_eq!(b["kind"], "gauge");
    assert_eq!(b["enabled"], true);
    assert_eq!(b["expression"], "pv_power * 0.001");
    assert!(b["latest_value"].is_null());
    // It shows in /tags too.
    assert_eq!(t.get("/api/tags/pv_kw").await.0, 200);

    // Invalid creations.
    for (body, needle) in [
        (
            json!({"key":"x1","name":"X","expression":"pv_power *"}),
            "position 10",
        ),
        (
            json!({"key":"x1","name":"X","expression":"pv_power + nope"}),
            "unknown tag 'nope'",
        ),
        (
            json!({"key":"x1","name":"X","expression":"x1 + 1"}),
            "itself",
        ),
        (json!({"key":"x1","name":"X","expression":""}), "empty"),
        (
            json!({"key":"pv_power","name":"X","expression":"1"}),
            "already exists",
        ),
        (
            json!({"key":"pi","name":"X","expression":"1"}),
            "function or constant",
        ),
        (json!({"key":"Bad","name":"X","expression":"1"}), "key"),
        (json!({"key":"x1","name":" ","expression":"1"}), "name"),
        (
            json!({"key":"x1","name":"X","kind":"weird","expression":"1"}),
            "kind",
        ),
        (json!({"key":"x1","name":"X"}), "invalid body"),
    ] {
        let (s, b) = t.call("POST", "/api/virtuals", Some(body.clone())).await;
        assert_eq!(s, 400, "{body} -> {b}");
        let err = b["error"].as_str().unwrap();
        assert!(err.contains(needle), "{body} -> {err}");
    }

    // Cycles: y depends on x; x may not then depend on y.
    for (k, e) in [("vx", "pv_power"), ("vy", "vx + 1")] {
        let (s, b) = t
            .call(
                "POST",
                "/api/virtuals",
                Some(json!({"key":k,"name":k,"expression":e})),
            )
            .await;
        assert_eq!(s, 200, "{b}");
    }
    let (s, b) = t
        .call(
            "PUT",
            "/api/virtuals/vx",
            Some(json!({"expression":"vy * 2"})),
        )
        .await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("cycle"), "{b}");
    // The key cannot change; other fields can.
    let (s, _) = t
        .call("PUT", "/api/virtuals/vx", Some(json!({"key":"other"})))
        .await;
    assert_eq!(s, 400);
    let (s, b) = t
        .call(
            "PUT",
            "/api/virtuals/vx",
            Some(json!({"name":"Renamed","enabled":false,"expression":"pv_power * 2"})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["name"], "Renamed");
    assert_eq!(b["enabled"], false);
    assert_eq!(b["expression"], "pv_power * 2");
    // Modbus tags are not virtuals.
    assert_eq!(
        t.call("PUT", "/api/virtuals/pv_power", Some(json!({"name":"x"})))
            .await
            .0,
        404
    );
    assert_eq!(
        t.call("DELETE", "/api/virtuals/pv_power", None).await.0,
        404
    );

    // Delete: refused while referenced; samples are kept.
    let vx = tag_id(&t, "vx").await;
    insert(&t, "vx", &[Utc::now()], &[1.0]).await;
    let (s, b) = t.call("DELETE", "/api/virtuals/vx", None).await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("vy"));
    assert_eq!(t.call("DELETE", "/api/virtuals/vy", None).await.0, 200);
    let (s, b) = t.call("DELETE", "/api/virtuals/vx", None).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(t.get("/api/virtuals/vx").await.0, 404);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM samples WHERE tag_id = $1")
        .bind(vx)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(kept, 1);

    // Validate (preview against tag_latest).
    let pv = tag_id(&t, "pv_power").await;
    sqlx::query("INSERT INTO tag_latest (tag_id, ts, value) VALUES ($1, now(), 1500)")
        .bind(pv)
        .execute(&t.pool)
        .await
        .unwrap();
    let v = |e: &str| json!({ "expression": e });
    let (s, b) = t
        .call("POST", "/api/virtuals/validate", Some(v("pv_power * 0.5")))
        .await;
    assert_eq!(s, 200);
    assert_eq!(b["ok"], true, "{b}");
    assert_eq!(b["value"], 750.0);
    assert_eq!(b["refs"], json!(["pv_power"]));
    let (_, b) = t
        .call("POST", "/api/virtuals/validate", Some(v("1 + (2")))
        .await;
    assert_eq!(b["ok"], false);
    assert_eq!(b["position"], 4);
    assert!(b["error"].as_str().unwrap().contains("unclosed"));
    let (_, b) = t
        .call("POST", "/api/virtuals/validate", Some(v("ac_power + zz")))
        .await;
    assert_eq!(b["ok"], false);
    assert_eq!(b["position"], 11);
    assert_eq!(b["refs"], json!(["ac_power", "zz"]));
    let (_, b) = t
        .call(
            "POST",
            "/api/virtuals/validate",
            Some(v("integral(pv_power)")),
        )
        .await;
    assert_eq!(b["ok"], true);
    assert!(b["value"].is_null());
    assert!(
        b["note"].as_str().unwrap().contains("n/a in preview"),
        "{b}"
    );
    // No latest value for ac_power: valid, but no preview value.
    let (_, b) = t
        .call("POST", "/api/virtuals/validate", Some(v("ac_power * 2")))
        .await;
    assert_eq!(b["ok"], true);
    assert!(b["value"].is_null());
    // Self/cycle checks when editing an existing tag.
    let (_, b) = t
        .call(
            "POST",
            "/api/virtuals/validate",
            Some(json!({"expression":"pv_kw + 1","key":"pv_kw"})),
        )
        .await;
    assert_eq!(b["ok"], false, "{b}");
}

#[tokio::test]
async fn backfill_recomputes_history() {
    let Some(t) = support::setup().await else {
        return;
    };
    // 60 polls a minute apart, ending an hour ago; both tags share each poll's ts.
    let end = Utc::now().trunc_subsecs(0) - Duration::hours(1);
    let ts: Vec<DateTime<Utc>> = (0..60).map(|i| end - Duration::minutes(60 - i)).collect();
    let pv: Vec<f64> = (0..60).map(|i| 1000.0 + i as f64).collect();
    insert(&t, "pv_power", &ts, &pv).await;
    insert(&t, "ac_power", &ts[..50], &vec![900.0; 50]).await;

    for (k, e, kind) in [
        ("pv_kw", "pv_power * 0.001", "gauge"),
        ("loss", "pv_power - ac_power", "gauge"),
        ("pv_kwh", "integral(pv_power)", "counter"),
        ("pv_step", "delta(pv_power)", "gauge"),
    ] {
        let (s, b) = t
            .call(
                "POST",
                "/api/virtuals",
                Some(json!({"key":k,"name":k,"expression":e,"kind":kind})),
            )
            .await;
        assert_eq!(s, 200, "{b}");
    }
    // A stale sample in the range is replaced.
    insert(&t, "pv_kw", &[ts[3]], &[-99.0]).await;

    assert_eq!(
        t.get("/api/virtuals/pv_kw/backfill").await.1["state"],
        "idle"
    );
    let (s, b) = t
        .call(
            "POST",
            "/api/virtuals/pv_kw/backfill",
            Some(json!({"from":"now-3h","to":"now"})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["started"], true);
    let st = wait_backfill(&t, "pv_kw").await;
    assert_eq!(st["state"], "done", "{st}");
    assert_eq!(st["written"], 60);
    assert_eq!(st["progress"], 1.0);

    let id = tag_id(&t, "pv_kw").await;
    let rows: Vec<(DateTime<Utc>, f64)> =
        sqlx::query_as("SELECT ts, value FROM samples WHERE tag_id = $1 ORDER BY ts")
            .bind(id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 60);
    assert_eq!(rows[0].0, ts[0]);
    assert!((rows[3].1 - 1.003).abs() < 1e-9);

    // Joined on identical ts: only the 50 polls with both inputs.
    t.call(
        "POST",
        "/api/virtuals/loss/backfill",
        Some(json!({"from": (end - Duration::hours(2)).timestamp_millis()})),
    )
    .await;
    let st = wait_backfill(&t, "loss").await;
    assert_eq!(st["written"], 50, "{st}");

    // integral continues from the value stored before the range.
    let kwh = tag_id(&t, "pv_kwh").await;
    insert(&t, "pv_kwh", &[end - Duration::hours(2)], &[10.0]).await;
    t.call(
        "POST",
        "/api/virtuals/pv_kwh/backfill",
        Some(json!({"from":"now-150m"})),
    )
    .await;
    let st = wait_backfill(&t, "pv_kwh").await;
    assert_eq!(st["state"], "done", "{st}");
    let last: f64 =
        sqlx::query_scalar("SELECT value FROM samples WHERE tag_id = $1 ORDER BY ts DESC LIMIT 1")
            .bind(kwh)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    // Trapezoid of a linear ramp 1000..1059 W over 59 min.
    let want = 10.0 + (1000.0 + 1059.0) / 2.0 * (59.0 * 60.0) / 3_600_000.0;
    assert!((last - want).abs() < 1e-9, "{last} vs {want}");

    // With live values after the range, the recomputed total is shifted to end where they go on.
    insert(&t, "pv_kwh", &[Utc::now() + Duration::minutes(5)], &[500.0]).await;
    t.call(
        "POST",
        "/api/virtuals/pv_kwh/backfill",
        Some(json!({"from":"now-150m"})),
    )
    .await;
    let st = wait_backfill(&t, "pv_kwh").await;
    assert_eq!(st["state"], "done", "{st}");
    let vals: Vec<f64> = sqlx::query_scalar(
        "SELECT value FROM samples WHERE tag_id = $1 AND ts > $2 AND ts < now() ORDER BY ts",
    )
    .bind(kwh)
    .bind(end - Duration::hours(2))
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(vals.len(), 60);
    assert!((vals[59] - 500.0).abs() < 1e-9, "{vals:?}");
    assert!((vals[0] - (500.0 - (want - 10.0))).abs() < 1e-9, "{vals:?}");

    // delta: first poll has no previous value.
    t.call(
        "POST",
        "/api/virtuals/pv_step/backfill",
        Some(json!({"from":"now-3h"})),
    )
    .await;
    let st = wait_backfill(&t, "pv_step").await;
    assert_eq!(st["written"], 59, "{st}");

    // The tiers include the backfilled data.
    let (s, b) = t
        .get("/api/series?tags=pv_kw&from=now-3h&to=now&tier=1m")
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        b["series"][0]["points"].as_array().unwrap().len(),
        60,
        "{b}"
    );

    // Bad requests.
    for body in [
        json!({"from":"now","to":"now-1h"}),
        json!({"from":"garbage"}),
        json!({"from": true}),
    ] {
        let (s, b) = t
            .call("POST", "/api/virtuals/pv_kw/backfill", Some(body.clone()))
            .await;
        assert_eq!(s, 400, "{body} -> {b}");
    }
    assert_eq!(
        t.call(
            "POST",
            "/api/virtuals/nope/backfill",
            Some(json!({"from":"now-1h"}))
        )
        .await
        .0,
        404
    );
}
