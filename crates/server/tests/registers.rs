//! Unit 12: register verification endpoints and test-read rerouting, with a fake collector
//! that claims and completes `device_requests` rows directly in the database.
mod support;

use std::time::Duration;

use serde_json::{json, Value};
use sqlx::PgPool;

/// Mark the collector as alive (it writes `collector_status` after every poll).
async fn collector_alive(pool: &PgPool) {
    common::settings::set(
        pool,
        common::settings::COLLECTOR_STATUS,
        &json!({"connected": true, "simulator": true}),
    )
    .await
    .unwrap();
}

/// Fake collector: wait for a pending request of `kind`, then complete it with `answer`
/// (`Ok` → done, `Err` → error). Returns the request's params.
async fn complete_next(pool: &PgPool, kind: &str, answer: Result<Value, Value>) -> Value {
    for _ in 0..100 {
        let row: Option<(i64, Value)> = sqlx::query_as(
            "UPDATE device_requests SET status = 'running', started_at = now()
              WHERE id = (SELECT id FROM device_requests WHERE status = 'pending' AND kind = $1
                           ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED)
             RETURNING id, params",
        )
        .bind(kind)
        .fetch_optional(pool)
        .await
        .unwrap();
        if let Some((id, params)) = row {
            let (status, result) = match answer {
                Ok(v) => ("done", v),
                Err(v) => ("error", v),
            };
            sqlx::query(
                "UPDATE device_requests SET status = $2, result = $3, finished_at = now() WHERE id = $1",
            )
            .bind(id)
            .bind(status)
            .bind(result)
            .execute(pool)
            .await
            .unwrap();
            return params;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no pending {kind} request");
}

#[tokio::test]
async fn verify_flow_and_summary() {
    let Some(t) = support::setup().await else {
        return;
    };
    // Nothing tested yet.
    let (s, b) = t.get("/api/registers/verify").await;
    assert_eq!(s, 200, "{b}");
    let total = b["summary"]["total"].as_u64().unwrap();
    assert!(total >= 24);
    assert_eq!(b["summary"]["untested"], total);
    assert_eq!(b["summary"]["ok"], 0);
    assert!(b["summary"]["tested_at"].is_null());
    assert!(b["last_request"].is_null());
    assert_eq!(b["tags"].as_array().unwrap().len() as u64, total);

    // Start a verification: it stays pending until the collector picks it up.
    let (s, b) = t.call("POST", "/api/registers/verify", None).await;
    assert_eq!(s, 200, "{b}");
    let id = b["request_id"].as_i64().unwrap();
    let (s, r) = t.get(&format!("/api/registers/requests/{id}")).await;
    assert_eq!(s, 200, "{r}");
    assert_eq!(r["kind"], "verify");
    assert_eq!(r["status"], "pending");
    assert!(r["result"].is_null());
    let (_, b) = t.get("/api/registers/verify").await;
    assert_eq!(b["last_request"]["id"], id);
    assert_eq!(b["last_request"]["status"], "pending");

    // The fake collector stores per-tag results, then completes the request.
    sqlx::query(
        "UPDATE tags SET last_test_at = now(), last_test_ok = true, last_test_raw = '{2400}',
                last_test_value = 240 WHERE key = 'l1_voltage'",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tags SET last_test_at = now(), last_test_ok = true, last_test_raw = '{65535}',
                last_test_value = 6553.5 WHERE key = 'l2_voltage'",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tags SET last_test_at = now(), last_test_ok = false,
                last_test_error = 'modbus exception: Illegal data address' WHERE key = 'battery_soc'",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    complete_next(
        &t.pool,
        "verify",
        Ok(json!({"simulated": true, "total": total, "ok": 2, "failed": 1, "results": []})),
    )
    .await;
    let (_, r) = t.get(&format!("/api/registers/requests/{id}")).await;
    assert_eq!(r["status"], "done");
    assert_eq!(r["result"]["simulated"], true);
    assert!(r["finished_at"].is_string());

    let (s, b) = t.get("/api/registers/verify").await;
    assert_eq!(s, 200);
    let sum = &b["summary"];
    assert_eq!(sum["ok"], 2);
    assert_eq!(sum["failed"], 1);
    // battery_soc is disabled in the catalog
    assert_eq!(sum["failed_enabled"], 0);
    assert_eq!(sum["untested"], total - 3);
    assert_eq!(sum["warnings"], 1);
    assert_eq!(sum["simulated"], true);
    assert!(sum["tested_at"].is_string());
    let tags = b["tags"].as_array().unwrap();
    let get = |k: &str| tags.iter().find(|x| x["key"] == k).unwrap().clone();
    let l1 = get("l1_voltage");
    assert_eq!(l1["last_test_raw"], json!([2400]));
    assert_eq!(l1["warnings"], json!([]));
    let l2 = get("l2_voltage");
    assert!(
        l2["warnings"][0].as_str().unwrap().contains("sentinel"),
        "{l2}"
    );
    let soc = get("battery_soc");
    assert_eq!(soc["last_test_ok"], false);
    assert!(soc["last_test_error"].as_str().unwrap().contains("Illegal"));

    // Editing a tested tag's register layout forgets its result.
    let (s, _) = t
        .call(
            "PUT",
            "/api/tags/l1_voltage",
            Some(json!({"address": 3500})),
        )
        .await;
    assert_eq!(s, 200);
    let (_, b) = t.get("/api/registers/verify").await;
    assert_eq!(b["summary"]["ok"], 1);

    // Unknown request -> 404
    assert_eq!(t.get("/api/registers/requests/999999").await.0, 404);
}

#[tokio::test]
async fn stale_requests_report_collector_not_responding() {
    let Some(t) = support::setup().await else {
        return;
    };
    let (_, b) = t.call("POST", "/api/registers/verify", None).await;
    let id = b["request_id"].as_i64().unwrap();
    sqlx::query(
        "UPDATE device_requests SET created_at = now() - interval '3 minutes' WHERE id = $1",
    )
    .bind(id)
    .execute(&t.pool)
    .await
    .unwrap();
    let (s, r) = t.get(&format!("/api/registers/requests/{id}")).await;
    assert_eq!(s, 200);
    assert_eq!(r["status"], "error");
    assert!(
        r["result"]["error"]
            .as_str()
            .unwrap()
            .contains("collector not responding"),
        "{r}"
    );
}

#[tokio::test]
async fn scan_validation_and_queue() {
    let Some(t) = support::setup().await else {
        return;
    };
    for bad in [
        json!({"fc": 6, "start": 0, "count": 10}),
        json!({"fc": 4, "start": 0, "count": 0}),
        json!({"fc": 4, "start": 0, "count": 126}),
        json!({"fc": 4, "start": -1, "count": 1}),
        json!({"fc": 4, "start": 65535, "count": 2}),
        json!({"fc": 4}),
    ] {
        let (s, b) = t
            .call("POST", "/api/registers/scan", Some(bad.clone()))
            .await;
        assert_eq!(s, 400, "{bad} -> {b}");
    }
    let (s, b) = t
        .call(
            "POST",
            "/api/registers/scan",
            Some(json!({"fc": 4, "start": 3000, "count": 125})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    let id = b["request_id"].as_i64().unwrap();
    let params = complete_next(
        &t.pool,
        "scan",
        Ok(json!({"fc": 4, "start": 3000, "count": 125, "words": [], "uncatalogued": [{"address": 3100, "value": 5}]})),
    )
    .await;
    assert_eq!(params, json!({"fc": 4, "start": 3000, "count": 125}));
    let (_, r) = t.get(&format!("/api/registers/requests/{id}")).await;
    assert_eq!(r["status"], "done");
    assert_eq!(r["result"]["uncatalogued"][0]["address"], 3100);
}

#[tokio::test]
async fn test_read_goes_through_the_collector() {
    let Some(t) = support::setup().await else {
        return;
    };
    // Simulator with no host: the direct fallback must never reach a real device.
    let cfg =
        json!({"host": "", "port": 502, "unit_id": 1, "poll_interval_s": 5.0, "simulator": true});
    assert_eq!(
        t.call("PUT", "/api/settings/modbus", Some(cfg)).await.0,
        200
    );
    collector_alive(&t.pool).await;

    // pv_power: u32 at fc4 address 1, scale 0.1
    let pool = t.pool.clone();
    let collector = tokio::spawn(async move {
        complete_next(
            &pool,
            "read",
            Ok(json!({"simulated": true, "fc": 4, "address": 1, "count": 2, "words": [1, 2], "ms": 7})),
        )
        .await
    });
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"tag_id": "pv_power"})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(
        collector.await.unwrap(),
        json!({"fc": 4, "address": 1, "count": 2})
    );
    assert_eq!(b["via"], "collector");
    assert_eq!(b["simulated"], true);
    assert_eq!(b["words"], json!([1, 2]));
    assert_eq!(b["raw"], 65538.0);
    assert!((b["value"].as_f64().unwrap() - 6553.8).abs() < 1e-6);
    assert_eq!(b["ms"], 7);
    assert_eq!(
        (b["fc"].clone(), b["address"].clone(), b["count"].clone()),
        (json!(4), json!(1), json!(2))
    );

    // Device errors surface as 400 with the collector's message.
    let pool = t.pool.clone();
    let collector = tokio::spawn(async move {
        complete_next(
            &pool,
            "read",
            Err(json!({"error": "inverter returned modbus exception: Illegal data address for fc3 1044+1"})),
        )
        .await
    });
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"address": 1044, "fc": 3, "dtype": "u16"})),
        )
        .await;
    collector.await.unwrap();
    assert_eq!(s, 400, "{b}");
    assert!(
        b["error"]
            .as_str()
            .unwrap()
            .contains("Illegal data address"),
        "{b}"
    );

    // Validation still happens before anything is queued.
    let (s, _) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"address": 1, "count": 126})),
        )
        .await;
    assert_eq!(s, 400);
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM device_requests WHERE status IN ('pending','running')",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(open, 0);

    // A stale collector status means no collector: the direct path is used (no host -> 400).
    sqlx::query("UPDATE settings SET updated_at = now() - interval '5 minutes' WHERE key = 'collector_status'")
        .execute(&t.pool)
        .await
        .unwrap();
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"tag_id": "pv_power"})),
        )
        .await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("host"), "{b}");
}

#[tokio::test]
async fn wait_cancels_unclaimed_requests() {
    let Some(t) = support::setup().await else {
        return;
    };
    let id = server::routes::registers::enqueue(
        &t.pool,
        "read",
        &json!({"fc": 4, "address": 0, "count": 1}),
    )
    .await
    .unwrap();
    let r = server::routes::registers::wait(&t.pool, id, Duration::from_millis(300))
        .await
        .unwrap();
    assert_eq!(r.status, "error");
    assert!(r.result.unwrap()["error"]
        .as_str()
        .unwrap()
        .starts_with("cancelled"));
}
