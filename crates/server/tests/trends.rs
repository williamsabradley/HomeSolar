mod support;

use axum::{
    body::Body,
    http::{header, HeaderMap, Request, StatusCode},
};
use chrono::{DateTime, Offset, TimeZone, Utc};
use serde_json::{json, Value};
use tower::ServiceExt;

/// GET returning (status, headers, body text).
async fn raw(t: &support::TestApp, path: &str) -> (StatusCode, HeaderMap, String) {
    let req = Request::get(path)
        .header(header::COOKIE, &t.cookie)
        .body(Body::empty())
        .unwrap();
    let res = t.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 64 << 20)
        .await
        .unwrap();
    (status, headers, String::from_utf8(bytes.to_vec()).unwrap())
}

/// POST/PUT a raw (possibly malformed) body.
async fn send_raw(t: &support::TestApp, method: &str, path: &str, body: &str) -> StatusCode {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, &t.cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    t.app.clone().oneshot(req).await.unwrap().status()
}

/// Insert `n` samples every `step` seconds from `base` (all tags share timestamps).
async fn insert_at(
    t: &support::TestApp,
    key: &str,
    base: DateTime<Utc>,
    n: i64,
    step: i64,
    f: impl Fn(i64) -> f64,
) {
    let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
        .bind(key)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let ts: Vec<DateTime<Utc>> = (0..n)
        .map(|i| base + chrono::Duration::seconds(i * step))
        .collect();
    let vals: Vec<f64> = (0..n).map(&f).collect();
    sqlx::query(
        "INSERT INTO samples (ts, tag_id, value)
         SELECT x.t, $2, x.v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)",
    )
    .bind(&ts)
    .bind(id)
    .bind(&vals)
    .execute(&t.pool)
    .await
    .unwrap();
}

/// Whole-second start one hour ago, and a window start 30 s before it.
fn hour_ago() -> (DateTime<Utc>, DateTime<Utc>) {
    let now = Utc::now().timestamp();
    let base = DateTime::from_timestamp(now - 3600, 0).unwrap();
    (base, base - chrono::Duration::seconds(30))
}

fn cfg(tags: &[&str]) -> Value {
    json!({
        "tags": tags.iter().map(|k| json!({"key": k})).collect::<Vec<_>>(),
        "range": {"preset": "24h"},
    })
}

#[tokio::test]
async fn saved_trends_crud_and_validation() {
    let Some(t) = support::setup().await else {
        return;
    };
    let (s, list) = t.get("/api/trends").await;
    assert_eq!(s, 200);
    assert_eq!(list, json!([]));

    let body = json!({
        "name": "  PV vs load ",
        "config": {
            "tags": [
                {"key": "pv_power", "color": "#f5b301", "style": "area", "show_minmax": true},
                {"key": "load_power", "axis": "right"}
            ],
            "range": {"preset": "7d"},
            "compare": "day",
            "custom": {"kept": true}
        }
    });
    let (s, tr) = t.call("POST", "/api/trends", Some(body)).await;
    assert_eq!(s, 200, "{tr}");
    let id = tr["id"].as_i64().unwrap();
    assert_eq!(tr["name"], "PV vs load");
    assert_eq!(tr["config"]["tags"][0]["axis"], "auto");
    assert_eq!(tr["config"]["tags"][0]["show_minmax"], true);
    assert_eq!(tr["config"]["tags"][1]["style"], "line");
    assert_eq!(tr["config"]["compare"], "day");
    assert_eq!(tr["config"]["custom"]["kept"], true);
    assert!(tr["created_at"].is_string() && tr["updated_at"].is_string());

    let (s, one) = t.get(&format!("/api/trends/{id}")).await;
    assert_eq!(s, 200);
    assert_eq!(one["name"], "PV vs load");

    // Rename only: config kept.
    let (s, up) = t
        .call(
            "PUT",
            &format!("/api/trends/{id}"),
            Some(json!({"name": "Solar"})),
        )
        .await;
    assert_eq!(s, 200, "{up}");
    assert_eq!(up["name"], "Solar");
    assert_eq!(up["config"]["compare"], "day");
    // Config only, with an absolute range.
    let (s, up) = t
        .call(
            "PUT",
            &format!("/api/trends/{id}"),
            Some(json!({"config": {"tags":[{"key":"pv_power"}], "range":{"from":"now-2h","to":"now"}}})),
        )
        .await;
    assert_eq!(s, 200, "{up}");
    assert_eq!(up["name"], "Solar");
    assert_eq!(up["config"]["range"]["from"], "now-2h");
    assert_eq!(up["config"]["tags"].as_array().unwrap().len(), 1);

    // Duplicate names (case-insensitive) are rejected; renaming to itself is fine.
    let (s, _) = t
        .call(
            "POST",
            "/api/trends",
            Some(json!({"name": "solar", "config": cfg(&["pv_power"])})),
        )
        .await;
    assert_eq!(s, 400);
    let (s, _) = t
        .call(
            "PUT",
            &format!("/api/trends/{id}"),
            Some(json!({"name": "Solar"})),
        )
        .await;
    assert_eq!(s, 200);
    let (s, other) = t
        .call(
            "POST",
            "/api/trends",
            Some(json!({"name": "Another", "config": cfg(&["load_power"])})),
        )
        .await;
    assert_eq!(s, 200);
    let (s, _) = t
        .call(
            "PUT",
            &format!("/api/trends/{}", other["id"]),
            Some(json!({"name": "SOLAR"})),
        )
        .await;
    assert_eq!(s, 400);

    // Invalid payloads.
    let bad = [
        json!({"config": cfg(&["pv_power"])}),
        json!({"name": "", "config": cfg(&["pv_power"])}),
        json!({"name": 5, "config": cfg(&["pv_power"])}),
        json!({"name": "x".repeat(101), "config": cfg(&["pv_power"])}),
        json!({"name": "x"}),
        json!({"name": "x", "config": cfg(&[])}),
        json!({"name": "x", "config": cfg(&["no_such_tag"])}),
        json!({"name": "x", "config": {"tags":[{"key":"pv_power","axis":"top"}],"range":{"preset":"24h"}}}),
        json!({"name": "x", "config": {"tags":[{"key":"pv_power","style":"pie"}],"range":{"preset":"24h"}}}),
        json!({"name": "x", "config": {"tags":[{"key":"pv_power"}],"range":{"preset":"3h"}}}),
        json!({"name": "x", "config": {"tags":[{"key":"pv_power"}],"range":{"from":"now","to":"now-1d"}}}),
        json!([1, 2]),
    ];
    for b in bad {
        let (s, e) = t.call("POST", "/api/trends", Some(b.clone())).await;
        assert_eq!(s, 400, "{b}: {e}");
        assert!(e["error"].is_string());
    }
    assert_eq!(send_raw(&t, "POST", "/api/trends", "{not json").await, 400);
    assert_eq!(send_raw(&t, "POST", "/api/trends", "").await, 400);
    assert_eq!(
        send_raw(&t, "PUT", &format!("/api/trends/{id}"), "{\"config\":{}}").await,
        400
    );

    let (s, list) = t.get("/api/trends").await;
    assert_eq!(s, 200);
    let names: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Another", "Solar"]);

    let (s, d) = t.call("DELETE", &format!("/api/trends/{id}"), None).await;
    assert_eq!(s, 200);
    assert_eq!(d["ok"], true);
    let (s, _) = t.call("DELETE", &format!("/api/trends/{id}"), None).await;
    assert_eq!(s, 404);
    let (s, _) = t.get(&format!("/api/trends/{id}")).await;
    assert_eq!(s, 404);
    let (s, _) = t.get("/api/trends/abc").await;
    assert_eq!(s, 404);
    let (s, _) = t
        .call("PUT", "/api/trends/999999", Some(json!({"name": "z"})))
        .await;
    assert_eq!(s, 404);
}

fn lines(body: &str) -> Vec<&str> {
    body.lines().collect()
}

#[tokio::test]
async fn csv_export_shape_tiers_and_cap() {
    let Some(t) = support::setup().await else {
        return;
    };
    let tz = common::Config::from_env().timezone;
    let (base, from) = hour_ago();
    // One hour at 10 s: pv ramps, load is constant; a counter for the last-value rule.
    insert_at(&t, "pv_power", base, 360, 10, |i| 1000.0 + i as f64).await;
    insert_at(&t, "load_power", base, 360, 10, |_| 500.0).await;
    insert_at(&t, "gen_total", base, 360, 10, |i| 100.0 + i as f64 * 0.01).await;
    let f = from.timestamp_millis();

    // Native raw rows.
    let (s, h, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power,load_power&from={f}&tier=raw"),
    )
    .await;
    assert_eq!(s, 200, "{body}");
    assert!(h[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with("text/csv"));
    assert!(h[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .contains("attachment"));
    assert_eq!(h["x-tier"], "raw");
    assert_eq!(h["x-truncated"], "false");
    let ls = lines(&body);
    assert_eq!(ls[0], "timestamp,pv_power,load_power");
    assert_eq!(ls.len(), 1 + 360, "{}", &body[..300.min(body.len())]);
    let first: Vec<&str> = ls[1].split(',').collect();
    assert_eq!(first.len(), 3);
    assert_eq!(first[1], "1000");
    assert_eq!(first[2], "500");
    assert_eq!(ls[360].split(',').nth(1), Some("1359"));
    // Timestamps are local time (TZ) with the zone's offset, ascending.
    let mut prev: Option<DateTime<Utc>> = None;
    for l in &ls[1..] {
        let ts = l.split(',').next().unwrap();
        let d = DateTime::parse_from_rfc3339(ts).unwrap();
        let want = tz
            .offset_from_utc_datetime(&d.naive_utc())
            .fix()
            .local_minus_utc();
        assert_eq!(d.offset().local_minus_utc(), want, "{ts}");
        let d = d.with_timezone(&Utc);
        assert!(prev.is_none_or(|p| p < d));
        prev = Some(d);
    }

    // Min/max columns.
    let (s, _, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power,load_power&from={f}&tier=1m&minmax=1"),
    )
    .await;
    assert_eq!(s, 200);
    let ls = lines(&body);
    assert_eq!(
        ls[0],
        "timestamp,pv_power,pv_power_min,pv_power_max,load_power,load_power_min,load_power_max"
    );
    // 1m tier: one row per minute bucket holding data (60 or 61).
    assert!((60..=61).contains(&(ls.len() - 1)), "{}", ls.len());
    for l in &ls[1..] {
        let c: Vec<f64> = l.split(',').skip(1).map(|x| x.parse().unwrap()).collect();
        assert_eq!(c.len(), 6, "{l}");
        assert!(c[1] <= c[0] && c[0] <= c[2], "{l}");
        assert_eq!(c[3], 500.0);
    }

    // Tier choice by points (like /series): 1 h in <= 20 rows needs 1m buckets re-bucketed.
    let (s, h, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power&from={f}&points=20"),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(h["x-tier"], "1m");
    let n = lines(&body).len() - 1;
    assert!(n > 0 && n <= 20, "{n}");
    let (_, h, _) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power&from={f}&points=5000"),
    )
    .await;
    assert_eq!(h["x-tier"], "raw");

    // Counters export the bucket's last value.
    let (_, _, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=gen_total&from={f}&tier=1h"),
    )
    .await;
    let ls = lines(&body);
    let last: f64 = ls[ls.len() - 1].split(',').nth(1).unwrap().parse().unwrap();
    assert!((last - 103.59).abs() < 1e-6, "{last}");

    // Row cap: raw and bucketed.
    let (s, h, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power,load_power&from={f}&tier=raw&max_rows=10"),
    )
    .await;
    assert_eq!(s, 200);
    assert_eq!(lines(&body).len(), 11);
    assert_eq!(h["x-truncated"], "true");
    assert_eq!(h["x-row-cap"], "10");
    assert!(h.contains_key("x-truncated-at"));
    let (_, h, body) = raw(
        &t,
        &format!(
            "/api/trends/export.csv?tags=pv_power&from={}&tier=1m&max_rows=5",
            base.timestamp_millis()
        ),
    )
    .await;
    // Cut on a bucket boundary: exactly 5 whole minute rows.
    let ls = lines(&body);
    assert_eq!(ls.len() - 1, 5, "{body}");
    assert_eq!(h["x-truncated"], "true");
    let t0 = DateTime::parse_from_rfc3339(ls[1].split(',').next().unwrap()).unwrap();
    let t4 = DateTime::parse_from_rfc3339(ls[5].split(',').next().unwrap()).unwrap();
    assert_eq!((t4 - t0).num_seconds(), 240);
    let cut = DateTime::parse_from_rfc3339(h["x-truncated-at"].to_str().unwrap()).unwrap();
    assert_eq!((cut - t4).num_seconds(), 60);
    // A cap that fits every row is not reported as truncated.
    let (_, h, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power&from={f}&tier=1m&max_rows=100"),
    )
    .await;
    assert_eq!(h["x-truncated"], "false");
    assert!(lines(&body).len() - 1 <= 61);

    // Rows are distinct timestamps across tags: two tags sampled 5 s apart give 720 rows, so a
    // 500-row cap truncates although neither tag alone has 500 samples.
    insert_at(
        &t,
        "ac_power",
        base + chrono::Duration::seconds(5),
        360,
        10,
        |_| 1.0,
    )
    .await;
    let (_, h, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power,ac_power&from={f}&tier=raw&max_rows=500"),
    )
    .await;
    assert_eq!(lines(&body).len() - 1, 500);
    assert_eq!(h["x-truncated"], "true");
    let last = DateTime::parse_from_rfc3339(lines(&body)[500].split(',').next().unwrap()).unwrap();
    let cut = DateTime::parse_from_rfc3339(h["x-truncated-at"].to_str().unwrap()).unwrap();
    assert_eq!((cut - last).num_seconds(), 5);
    let (_, h, body) = raw(
        &t,
        &format!("/api/trends/export.csv?tags=pv_power,ac_power&from={f}&tier=raw"),
    )
    .await;
    assert_eq!(lines(&body).len() - 1, 720);
    assert_eq!(h["x-truncated"], "false");

    // Errors.
    for q in [
        "tags=nope",
        "tags=",
        "tags=pv_power&tier=5m",
        "tags=pv_power&from=now&to=now-1h",
        "tags=pv_power&from=garbage",
    ] {
        let (s, _, b) = raw(&t, &format!("/api/trends/export.csv?{q}")).await;
        assert_eq!(s, 400, "{q}: {b}");
    }
}

#[tokio::test]
async fn stats_math() {
    let Some(t) = support::setup().await else {
        return;
    };
    let (base, from) = hour_ago();
    insert_at(&t, "pv_power", base, 360, 10, |_| 1000.0).await;
    insert_at(&t, "load_power", base, 360, 10, |i| i as f64).await;
    let f = from.timestamp_millis();

    let (s, b) = t
        .get(&format!(
            "/api/trends/stats?tags=pv_power,load_power&from={f}"
        ))
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["tier"], "raw");
    assert_eq!(b["bucket_s"], 0);
    let pv = &b["stats"][0];
    assert_eq!(pv["key"], "pv_power");
    assert_eq!(pv["count"], 360);
    assert_eq!(pv["min"], 1000.0);
    assert_eq!(pv["max"], 1000.0);
    assert_eq!(pv["avg"], 1000.0);
    assert_eq!(pv["delta"], 0.0);
    // 359 intervals of 10 s at 1 kW.
    let kwh = pv["integral_kwh"].as_f64().unwrap();
    assert!((kwh - 3590.0 / 3600.0).abs() < 1e-6, "{kwh}");
    let load = &b["stats"][1];
    assert_eq!(load["first"], 0.0);
    assert_eq!(load["last"], 359.0);
    assert_eq!(load["delta"], 359.0);
    assert_eq!(load["min"], 0.0);
    assert_eq!(load["max"], 359.0);
    assert!((load["avg"].as_f64().unwrap() - 179.5).abs() < 1e-9);
    assert!(load["first_ts"].as_i64().unwrap() < load["last_ts"].as_i64().unwrap());

    // An aggregate tier: same counts/extremes, integral from bucket means (≈ 1 kWh).
    let (s, b) = t
        .get(&format!(
            "/api/trends/stats?tags=pv_power,load_power&from={f}&tier=1m"
        ))
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["tier"], "1m");
    assert_eq!(b["bucket_s"], 60);
    let pv = &b["stats"][0];
    assert_eq!(pv["count"], 360);
    assert_eq!(pv["avg"], 1000.0);
    let kwh = pv["integral_kwh"].as_f64().unwrap();
    assert!((kwh - 1.0).abs() < 0.02, "{kwh}");
    // first/last come from raw samples while raw covers the window.
    assert_eq!(b["stats"][1]["first"], 0.0);
    assert_eq!(b["stats"][1]["last"], 359.0);

    // Non-power tags have no integral; a tag without data has count 0.
    let (s, b) = t
        .get(&format!("/api/trends/stats?tags=pv1_voltage&from={f}"))
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["stats"][0]["count"], 0);
    assert!(b["stats"][0]["integral_kwh"].is_null());
    assert!(b["stats"][0]["avg"].is_null());

    for q in [
        "tags=nope",
        "tags=pv_power&tier=2m",
        "tags=pv_power&from=now&to=now-1h",
    ] {
        let (s, _) = t.get(&format!("/api/trends/stats?{q}")).await;
        assert_eq!(s, 400, "{q}");
    }
}
