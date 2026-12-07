mod support;

use serde_json::Value;

fn pts(body: &Value, i: usize) -> &Vec<Value> {
    body["series"][i]["points"].as_array().unwrap()
}

#[tokio::test]
async fn tiers_follow_span() {
    let Some(t) = support::setup().await else {
        return;
    };
    // 40 days of hourly samples plus the last hour at 10 s. (Tier choice depends on the span,
    // not on how much data exists; a full year would be slow because of chunk creation.)
    t.insert_samples("pv_power", 40 * 24, 3600, |i| (i % 24) as f64)
        .await;
    t.insert_samples("pv_power", 360, 10, |i| 1000.0 + i as f64)
        .await;
    // A monotonically increasing counter.
    t.insert_samples("gen_total", 30 * 24, 3600, |i| i as f64)
        .await;
    // The data predates any materialization (like an upgraded install): catch_up must
    // materialize it, otherwise it would vanish from the aggregates once raw is dropped below.
    server::tiering::catch_up(&t.pool).await.unwrap();

    let cases = [
        ("now-1h", 1000, "raw"),
        ("now-24h", 1000, "1m"),
        ("now-30d", 1000, "15m"),
        ("now-1y", 1000, "1h"),
        ("now-5y", 1000, "1d"),
        ("now-1h", 50, "1m"),
    ];
    for (from, points, tier) in cases {
        let (s, body) = t
            .get(&format!(
                "/api/series?tags=pv_power&from={from}&points={points}"
            ))
            .await;
        assert_eq!(s, 200, "{body}");
        assert_eq!(body["tier"], tier, "{from} {points}: {body}");
        let n = pts(&body, 0).len();
        assert!(n > 0 && n <= points, "{from}: {n} points");
        let b = body["bucket_s"].as_i64().unwrap();
        assert!(b >= 1);
    }

    // The 1y view includes the oldest (materialized) data, not only the recent tail.
    let (_, body) = t.get("/api/series?tags=pv_power&from=now-1y").await;
    let p = pts(&body, 0);
    let first = p[0][0].as_i64().unwrap();
    let old = chrono::Utc::now().timestamp_millis() - 39 * 86_400_000;
    assert!(first < old, "first point {first}");
    // min <= avg <= max
    for row in p {
        let (a, lo, hi) = (
            row[1].as_f64().unwrap(),
            row[2].as_f64().unwrap(),
            row[3].as_f64().unwrap(),
        );
        assert!(lo <= a + 1e-9 && a <= hi + 1e-9, "{row}");
    }

    // Forced tiers.
    for tier in ["raw", "1m", "15m", "1h", "1d"] {
        let (s, body) = t
            .get(&format!(
                "/api/series?tags=pv_power&from=now-7d&points=500&tier={tier}"
            ))
            .await;
        assert_eq!(s, 200, "{body}");
        assert_eq!(body["tier"], tier);
        assert!(!pts(&body, 0).is_empty(), "{tier}: {body}");
        assert!(pts(&body, 0).len() <= 500);
    }
    let (s, _) = t.get("/api/series?tags=pv_power&tier=5m").await;
    assert_eq!(s, 400);

    // Counters report the bucket's last value in the avg slot.
    let (_, body) = t
        .get("/api/series?tags=gen_total&from=now-30d&tier=1d")
        .await;
    for row in pts(&body, 0) {
        assert_eq!(
            row[1], row[3],
            "counter avg slot should be last (= max): {row}"
        );
    }

    // Tier extents.
    let (s, tiers) = t.get("/api/series/tiers").await;
    assert_eq!(s, 200);
    let tiers = tiers.as_array().unwrap();
    assert_eq!(tiers.len(), 5);
    for (i, name) in ["raw", "1m", "15m", "1h", "1d"].iter().enumerate() {
        assert_eq!(tiers[i]["tier"], *name);
        assert!(tiers[i]["oldest"].as_i64().unwrap() < old);
        assert!(tiers[i]["newest"].as_i64().is_some());
    }

    // Rollover drops old raw data: aggregates survive and are used automatically.
    sqlx::query("DELETE FROM samples WHERE ts < now() - interval '2 days'")
        .execute(&t.pool)
        .await
        .unwrap();
    let (s, body) = t
        .get("/api/series?tags=pv_power&from=now-30d&to=now-29d&points=2000")
        .await;
    assert_eq!(s, 200, "{body}");
    assert_ne!(body["tier"], "raw", "{body}");
    assert!(!pts(&body, 0).is_empty(), "{body}");
}
