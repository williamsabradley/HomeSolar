mod support;

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use server::events::{Detector, DetectorState, STATE_KEY};

const TZ: Tz = chrono_tz::Australia::Perth;

/// Normal readings; `poll` overrides some of them.
const NORMAL: &[(&str, f64)] = &[
    ("inverter_status", 1.0),
    ("fault_code", 0.0),
    ("derating_mode", 0.0),
    ("inverter_temp", 40.0),
    ("l1_voltage", 240.0),
    ("l2_voltage", 241.0),
    ("l3_voltage", 239.0),
    ("grid_frequency", 50.0),
    ("pv1_voltage", 400.0),
    ("pv2_voltage", 390.0),
    ("pv_power", 0.0),
];

async fn tag_id(t: &support::TestApp, key: &str) -> i32 {
    sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
        .bind(key)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

/// Simulate one collector poll at `ts`: upsert `tag_latest` and the collector status.
async fn poll(t: &support::TestApp, ts: DateTime<Utc>, overrides: &[(&str, f64)], connected: bool) {
    for (key, v) in NORMAL {
        let v = overrides
            .iter()
            .find(|(k, _)| k == key)
            .map_or(*v, |(_, v)| *v);
        let id = tag_id(t, key).await;
        sqlx::query(
            "INSERT INTO tag_latest (tag_id, ts, value) VALUES ($1, $2, $3)
             ON CONFLICT (tag_id) DO UPDATE SET ts = EXCLUDED.ts, value = EXCLUDED.value",
        )
        .bind(id)
        .bind(ts)
        .bind(v)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    common::settings::set(
        &t.pool,
        common::settings::COLLECTOR_STATUS,
        &json!({"connected": connected, "last_poll": ts, "last_error": if connected { Value::Null } else { json!("timeout") }}),
    )
    .await
    .unwrap();
}

async fn active(t: &support::TestApp) -> Vec<Value> {
    let (s, v) = t.get("/api/events/active").await;
    assert_eq!(s, 200);
    v.as_array().unwrap().clone()
}

#[tokio::test]
async fn fault_recovery_ack_rules_summary() {
    let Some(t) = support::setup().await else {
        return;
    };
    let base = Utc::now();
    let at = |s: i64| base + Duration::seconds(s);

    // Normal operation: nothing to report (first status is just remembered).
    poll(&t, at(0), &[], true).await;
    let mut det = Detector::load(&t.pool).await.unwrap();
    assert!(det.step(&t.pool, TZ, at(0)).await.unwrap().is_empty());
    assert!(active(&t).await.is_empty());

    // Fault: status 3 + fault code 302.
    poll(
        &t,
        at(5),
        &[("inverter_status", 3.0), ("fault_code", 302.0)],
        true,
    )
    .await;
    let evs = det.step(&t.pool, TZ, at(5)).await.unwrap();
    let kinds: Vec<&str> = evs.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, vec!["status_change", "fault"]);
    assert_eq!(evs[0].message, "Inverter status: Fault (was Normal)");
    assert!(!evs[0].active, "status changes are one-off events");
    let act = active(&t).await;
    assert_eq!(act.len(), 1);
    let fault = &act[0];
    assert_eq!(fault["severity"], "fault");
    assert_eq!(fault["kind"], "fault");
    assert_eq!(fault["code"], 302);
    assert_eq!(fault["tag"], "fault_code");
    assert_eq!(fault["value"], 302.0);
    assert_eq!(
        fault["message"],
        "Inverter fault: No AC connection (grid lost) (fault code 302)"
    );
    let fault_id = fault["id"].as_i64().unwrap();

    // Still faulted: no duplicates, also not after a restart (state rebuilt from the DB).
    poll(
        &t,
        at(10),
        &[("inverter_status", 3.0), ("fault_code", 302.0)],
        true,
    )
    .await;
    assert!(det.step(&t.pool, TZ, at(10)).await.unwrap().is_empty());
    let mut det = Detector::load(&t.pool).await.unwrap();
    assert!(det.step(&t.pool, TZ, at(10)).await.unwrap().is_empty());
    assert_eq!(active(&t).await.len(), 1);

    // Acknowledge.
    let (s, v) = t
        .call("POST", &format!("/api/events/{fault_id}/ack"), None)
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["acknowledged_by"], support::TEST_USER);
    assert!(v["acknowledged_at"].is_string());
    assert_eq!(v["active"], true);
    let (s, _) = t.call("POST", "/api/events/999999/ack", None).await;
    assert_eq!(s, 404);

    // Recovery clears the fault and logs the status change.
    poll(&t, at(15), &[], true).await;
    let evs = det.step(&t.pool, TZ, at(15)).await.unwrap();
    assert_eq!(evs.len(), 2);
    let cleared = evs.iter().find(|e| e.id == fault_id).unwrap();
    assert!(cleared.cleared_at.is_some());
    assert!(!cleared.active);
    assert!(active(&t).await.is_empty());

    // Filters and pagination.
    let (s, v) = t.get("/api/events?severity=fault").await;
    assert_eq!(s, 200);
    assert_eq!(v["total"], 1);
    let (_, v) = t.get("/api/events?kind=status_change&limit=1").await;
    assert_eq!(v["total"], 2);
    assert_eq!(v["events"].as_array().unwrap().len(), 1);
    // Newest first.
    assert_eq!(
        v["events"][0]["message"],
        "Inverter status: Normal (was Fault)"
    );
    let (_, v) = t.get("/api/events?q=GRID%20lost").await;
    assert_eq!(v["total"], 1);
    let (_, v) = t.get("/api/events?active=true").await;
    assert_eq!(v["total"], 0);
    let (_, v) = t.get("/api/events?acknowledged=false").await;
    assert_eq!(v["total"], 2);
    let (s, _) = t.get("/api/events?severity=bogus").await;
    assert_eq!(s, 400);
    let (s, _) = t.get("/api/events?limit=0").await;
    assert_eq!(s, 400);

    // Rules: validation.
    for bad in [
        json!([{"tag": "no_such_tag", "op": ">", "value": 1}]),
        json!([{"tag": "pv_power", "op": "=>", "value": 1}]),
        json!([{"tag": "pv_power", "op": ">", "value": 1, "for_s": -5}]),
        json!([{"tag": "pv_power", "op": ">", "value": 1, "severity": "critical"}]),
        json!([{"tag": "pv_power", "op": ">", "value": "x"}]),
        json!({"tag": "pv_power"}),
    ] {
        let (s, v) = t.call("PUT", "/api/events/rules", Some(bad.clone())).await;
        assert_eq!(s, 400, "{bad} → {v}");
        assert!(v["error"].is_string());
    }
    let (s, rules) = t
        .call(
            "PUT",
            "/api/events/rules",
            Some(json!([{"tag": "pv_power", "op": ">", "value": 100, "for_s": 10, "severity": "info"}])),
        )
        .await;
    assert_eq!(s, 200, "{rules}");
    let rule_id = rules[0]["id"].as_str().unwrap().to_string();
    assert!(rule_id.starts_with('r') && rule_id.len() == 9, "{rule_id}");
    assert_eq!(rules[0]["enabled"], true);
    let (_, got) = t.get("/api/events/rules").await;
    assert_eq!(got, rules);

    // Rule must hold for 10 s before raising.
    poll(&t, at(20), &[("pv_power", 500.0)], true).await;
    assert!(det.step(&t.pool, TZ, at(20)).await.unwrap().is_empty());
    poll(&t, at(31), &[("pv_power", 500.0)], true).await;
    let evs = det.step(&t.pool, TZ, at(31)).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "rule");
    assert_eq!(evs[0].severity, "info");
    assert_eq!(evs[0].message, "Solar DC Power > 100 W (now 500 W)");
    // A brief dip does not clear it (hysteresis): false must last 10 s.
    poll(&t, at(36), &[("pv_power", 50.0)], true).await;
    assert!(det.step(&t.pool, TZ, at(36)).await.unwrap().is_empty());
    poll(&t, at(41), &[("pv_power", 500.0)], true).await;
    assert!(det.step(&t.pool, TZ, at(41)).await.unwrap().is_empty());
    assert_eq!(active(&t).await.len(), 1);
    // A restart keeps the rule's event (its ident is restored from the event).
    let mut det = Detector::load(&t.pool).await.unwrap();
    assert!(det.step(&t.pool, TZ, at(41)).await.unwrap().is_empty());
    // Editing the rule replaces its active event.
    let mut edited = rules.clone();
    edited[0]["severity"] = json!("warning");
    let (s, saved) = t.call("PUT", "/api/events/rules", Some(edited)).await;
    assert_eq!(s, 200);
    assert_eq!(saved[0]["id"], rule_id.as_str());
    let evs = det.step(&t.pool, TZ, at(42)).await.unwrap();
    assert_eq!(evs.len(), 2);
    assert!(evs[0].cleared_at.is_some());
    assert_eq!(evs[1].severity, "warning");
    assert!(evs[1].active);
    // Deleting the rule clears its event.
    let (s, _) = t.call("PUT", "/api/events/rules", Some(json!([]))).await;
    assert_eq!(s, 200);
    let evs = det.step(&t.pool, TZ, at(43)).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert!(evs[0].cleared_at.is_some());
    assert!(active(&t).await.is_empty());

    // Collector disconnected for longer than disconnect_for_s (set to 10 s here; the default
    // is 60 s) → warning; reconnect clears.
    let (s, _) = t
        .call(
            "PUT",
            "/api/events/config",
            Some(json!({"disconnect_for_s": 10.0})),
        )
        .await;
    assert_eq!(s, 200);
    poll(&t, at(45), &[], false).await;
    assert!(det.step(&t.pool, TZ, at(45)).await.unwrap().is_empty());
    let evs = det.step(&t.pool, TZ, at(56)).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "collector_disconnected");
    assert_eq!(
        evs[0].message,
        "Collector disconnected from the inverter: timeout"
    );
    poll(&t, at(60), &[], true).await;
    let evs = det.step(&t.pool, TZ, at(60)).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert!(evs[0].cleared_at.is_some());

    // Config validation.
    let (s, _) = t
        .call(
            "PUT",
            "/api/events/config",
            Some(json!({"grid_v_min": 300})),
        )
        .await;
    assert_eq!(s, 400);
    let (s, _) = t
        .call("PUT", "/api/events/config", Some(json!({"nope": 1})))
        .await;
    assert_eq!(s, 400);
    let (s, v) = t
        .call(
            "PUT",
            "/api/events/config",
            Some(json!({"temp_warn_c": 65})),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["temp_warn_c"], 65.0);
    assert_eq!(v["grid_v_max"], 253.0);
    let (_, v) = t.get("/api/events/config").await;
    assert_eq!(v["temp_warn_c"], 65.0);

    // Summary: 1 fault, 2 status changes + 1 rule (info), 2 warnings (edited rule, collector);
    // nothing active.
    let (s, v) = t.get("/api/events/summary").await;
    assert_eq!(s, 200);
    assert_eq!(v["last_24h"]["fault"], 1);
    assert_eq!(v["last_24h"]["info"], 3);
    assert_eq!(v["last_24h"]["warning"], 2);
    assert_eq!(v["last_24h"]["total"], 6);
    assert_eq!(v["last_7d"]["total"], 6);
    assert_eq!(v["active_count"], 0);

    // Per-day counts.
    let (s, v) = t.get("/api/events/daily?days=7").await;
    assert_eq!(s, 200);
    let days = v.as_array().unwrap();
    assert_eq!(days.len(), 7);
    let sum: i64 = days
        .iter()
        .map(|d| {
            d["info"].as_i64().unwrap()
                + d["warning"].as_i64().unwrap()
                + d["fault"].as_i64().unwrap()
        })
        .sum();
    assert_eq!(sum, 6);
    let (s, _) = t.get("/api/events/daily?days=0").await;
    assert_eq!(s, 400);

    // Acknowledge everything that is left.
    let (s, v) = t.call("POST", "/api/events/ack-all", None).await;
    assert_eq!(s, 200);
    assert_eq!(v["acknowledged"], 5);
    let (_, v) = t.get("/api/events?acknowledged=false").await;
    assert_eq!(v["total"], 0);
}

#[tokio::test]
async fn daily_summary_after_midnight() {
    let Some(t) = support::setup().await else {
        return;
    };
    let now = Utc::now();
    let today = now.with_timezone(&TZ).date_naive();
    let yesterday = today - Duration::days(1);
    // Yesterday's daily counters (local noon and evening).
    let noon = TZ
        .from_local_datetime(&yesterday.and_hms_opt(12, 0, 0).unwrap())
        .unwrap()
        .with_timezone(&Utc);
    for (key, a, b) in [
        ("gen_today", 10.0, 25.4),
        ("load_today", 8.0, 18.2),
        ("import_today", 1.0, 5.1),
        ("export_today", 3.0, 12.3),
    ] {
        let id = tag_id(&t, key).await;
        for (ts, v) in [(noon, a), (noon + Duration::hours(6), b)] {
            sqlx::query("INSERT INTO samples (ts, tag_id, value) VALUES ($1, $2, $3)")
                .bind(ts)
                .bind(id)
                .bind(v)
                .execute(&t.pool)
                .await
                .unwrap();
        }
    }
    // First run only remembers the date: no summary.
    let mut det = Detector::load(&t.pool).await.unwrap();
    det.step(&t.pool, TZ, now).await.unwrap();
    assert_eq!(det.state.summary_date, Some(yesterday));

    // Pretend the last summary was two days ago.
    common::settings::set(
        &t.pool,
        STATE_KEY,
        &DetectorState {
            last_status: None,
            summary_date: Some(yesterday - Duration::days(1)),
        },
    )
    .await
    .unwrap();
    let mut det = Detector::load(&t.pool).await.unwrap();
    let evs = det.step(&t.pool, TZ, now).await.unwrap();
    let s = evs.iter().find(|e| e.kind == "daily_summary").unwrap();
    assert_eq!(s.severity, "info");
    assert_eq!(
        s.message,
        format!(
            "Daily summary {yesterday}: generated 25.4 kWh, used 18.2 kWh, imported 5.1 kWh, exported 12.3 kWh"
        )
    );
    assert_eq!(s.data["generation"], 25.4);
    assert!(!s.active);
    // Only once.
    assert!(det
        .step(&t.pool, TZ, now)
        .await
        .unwrap()
        .iter()
        .all(|e| e.kind != "daily_summary"));
    let stored: DetectorState = common::settings::get(&t.pool, STATE_KEY)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.summary_date, Some(yesterday));
}
