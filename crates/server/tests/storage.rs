mod support;

use chrono::{DateTime, Utc};
use serde_json::json;

#[tokio::test]
async fn storage_info_cap_validation_and_rollover() {
    let Some(t) = support::setup().await else {
        return;
    };

    // 10 days of samples every 5 minutes -> 11 daily raw chunks.
    t.insert_samples("pv_power", 10 * 288, 300, |i| (i % 100) as f64)
        .await;
    // Exercise the aggregate path too when unit 3's aggregates are not present.
    let has_1m: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM timescaledb_information.continuous_aggregates WHERE view_name = 'samples_1m')",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    if !has_1m {
        sqlx::query(
            "CREATE MATERIALIZED VIEW samples_1m WITH (timescaledb.continuous) AS
             SELECT time_bucket('1 minute', ts) AS bucket, tag_id, avg(value) AS avg
               FROM samples GROUP BY 1, 2 WITH NO DATA",
        )
        .execute(&t.pool)
        .await
        .unwrap();
    }

    // GET shape
    let (s, b) = t.get("/api/storage").await;
    assert_eq!(s, 200, "{b}");
    assert!(b["max_db_gb"].as_f64().unwrap() > 0.0);
    assert!(b["total_bytes"].as_i64().unwrap() > 0);
    assert!(b["last_rollover"].is_null());
    let tables = b["tables"].as_array().unwrap();
    let raw = tables.iter().find(|x| x["name"] == "samples").unwrap();
    assert_eq!(raw["tier"], "raw");
    assert!(raw["bytes"].as_i64().unwrap() > 0);
    let raw_chunks = raw["chunks"].as_i64().unwrap();
    assert!(raw_chunks >= 10, "{raw}");
    assert!(raw["oldest"].is_string() && raw["newest"].is_string());
    assert!(tables.iter().any(|x| x["name"] == "samples_1m"));

    // PUT validation
    for bad in [
        json!({"max_db_gb": 0.01}),
        json!({"max_db_gb": 20000}),
        json!({"max_db_gb": -1}),
        json!({"max_db_gb": "x"}),
        json!({}),
    ] {
        let (s, b) = t.call("PUT", "/api/storage", Some(bad.clone())).await;
        assert_eq!(s, 400, "{bad} -> {b}");
        assert!(b["error"].is_string());
    }
    let (s, b) = t
        .call("PUT", "/api/storage", Some(json!({"max_db_gb": 25.5})))
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(t.get("/api/storage").await.1["max_db_gb"], 25.5);

    // Under the cap: a manual run drops nothing.
    let (s, b) = t.call("POST", "/api/storage/rollover", None).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["dropped_chunks"].as_array().unwrap().len(), 0);

    // Fully materialize the 1m aggregate so we can check its history survives raw drops.
    sqlx::query("CALL refresh_continuous_aggregate('samples_1m', NULL, now() - interval '1 day')")
        .execute(&t.pool)
        .await
        .unwrap();
    let agg_oldest = || async {
        sqlx::query_scalar::<_, Option<DateTime<Utc>>>("SELECT min(bucket) FROM samples_1m")
            .fetch_one(&t.pool)
            .await
            .unwrap()
            .unwrap()
    };
    let agg_oldest_before = agg_oldest().await;

    // A tiny cap (below the API minimum, so set directly) forces a rollover.
    common::settings::set(
        &t.pool,
        common::settings::STORAGE,
        &json!({"max_db_gb": 0.000001}),
    )
    .await
    .unwrap();
    let (s, b) = t.call("POST", "/api/storage/rollover", None).await;
    assert_eq!(s, 200, "{b}");
    let dropped = b["dropped_chunks"].as_array().unwrap();
    let raw_dropped: Vec<_> = dropped.iter().filter(|d| d["table"] == "samples").collect();
    assert!(raw_dropped.len() >= 5, "{b}");
    let keep_cutoff = Utc::now() - chrono::Duration::days(4);
    for d in &raw_dropped {
        let end: DateTime<Utc> = d["range_end"].as_str().unwrap().parse().unwrap();
        assert!(end <= keep_cutoff, "{d}");
    }
    // Raw chunks go before any aggregate chunk.
    let first_agg = dropped.iter().position(|d| d["table"] != "samples");
    if let Some(i) = first_agg {
        assert!(dropped[i..].iter().all(|d| d["table"] != "samples"), "{b}");
    }
    assert_eq!(b["still_over_cap"], true);

    // The most recent four days of raw data (the raw keep window) remain intact.
    let (oldest, n_recent): (DateTime<Utc>, i64) = sqlx::query_as(
        "SELECT min(ts), count(*) FILTER (WHERE ts >= now() - interval '4 days') FROM samples",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(oldest <= keep_cutoff, "oldest raw {oldest}");
    assert!(
        oldest >= keep_cutoff - chrono::Duration::days(1),
        "oldest raw {oldest}"
    );
    assert!(n_recent >= 4 * 288 - 2, "{n_recent}");

    // Status persisted, events logged, chunk count reduced.
    let (_, b) = t.get("/api/storage").await;
    let lr = &b["last_rollover"];
    assert!(lr["dropped_chunks"].as_array().unwrap().len() >= 5, "{b}");
    // (after may exceed before: materializing the aggregate first can add more than the drops free)
    assert!(lr["before_bytes"].as_i64().unwrap() > 0 && lr["after_bytes"].as_i64().unwrap() > 0);
    let raw = b["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "samples")
        .unwrap()
        .clone();
    assert!(raw["chunks"].as_i64().unwrap() <= 5, "{raw}");
    let msgs: Vec<String> =
        sqlx::query_scalar("SELECT message FROM events WHERE source = 'system' ORDER BY id")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert!(
        msgs.iter()
            .any(|m| m.starts_with("Rollover dropped") && m.contains("raw chunks before")),
        "{msgs:?}"
    );
    assert!(msgs.iter().any(|m| m.contains("still")), "{msgs:?}");

    // Running again drops no more raw data (keep window reached).
    let (_, b) = t.call("POST", "/api/storage/rollover", None).await;
    assert!(
        b["dropped_chunks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["table"] != "samples"),
        "{b}"
    );
    // Neither run recomputed the aggregate over the dropped raw range (that would empty it).
    assert_eq!(agg_oldest().await, agg_oldest_before);
    let (_, b) = t.get("/api/storage").await;
    assert_eq!(b["over_cap"], true);
    assert!(b["last_message"].as_str().unwrap().contains("still"), "{b}");
    // The empty second run did not replace the last real rollover.
    assert!(!b["last_rollover"]["dropped_chunks"]
        .as_array()
        .unwrap()
        .is_empty());
}
