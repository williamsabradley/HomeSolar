mod support;

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde_json::{json, Value};

const TZ: chrono_tz::Tz = chrono_tz::Australia::Perth;

/// Synthetic minute of a local day: (pv, ac, load, import, export) in W.
fn minute(m: i64) -> (f64, f64, f64, f64, f64) {
    let pv = if (360..1080).contains(&m) {
        3000.0 * (std::f64::consts::PI * (m - 360) as f64 / 720.0).sin()
    } else {
        0.0
    };
    let ac = 0.96 * pv;
    let load = if (420..1020).contains(&m) {
        800.0
    } else {
        400.0
    };
    let home = ac.min(load);
    (pv, ac, load, load - home, ac - home)
}

async fn insert(t: &support::TestApp, key: &str, ts: &[DateTime<Utc>], vals: &[f64]) {
    let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
        .bind(key)
        .fetch_one(&t.pool)
        .await
        .unwrap();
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

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn close(a: f64, b: f64, tol: f64, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: got {a}, expected {b}");
}

#[tokio::test]
async fn day_night_reports() {
    // Local calendar periods follow TZ; make them deterministic.
    std::env::set_var("TZ", "Australia/Perth");
    let Some(t) = support::setup().await else {
        return;
    };
    let today = Utc::now().with_timezone(&TZ).date_naive();
    let first = today - Duration::days(3);
    let start = TZ
        .from_local_datetime(&first.and_hms_opt(0, 0, 0).unwrap())
        .unwrap()
        .with_timezone(&Utc);
    let end = start + Duration::days(3);

    let mut ts = Vec::new();
    let mut cols: [Vec<f64>; 5] = Default::default();
    // Expected per-day values (identical for the three days), W·min.
    let (mut day_load, mut night_load, mut solar, mut day_imp, mut night_imp, mut export) =
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut day_min = 0;
    for m in 0..1440 {
        let (pv, ac, load, imp, exp) = minute(m);
        if pv > 50.0 {
            day_load += load;
            day_imp += imp;
            day_min += 1;
        } else {
            night_load += load;
            night_imp += imp;
        }
        solar += ac.min(load);
        export += exp;
    }
    let kwh = |wmin: f64| wmin / 60.0 / 1000.0;
    for d in 0..3 {
        for m in 0..1440 {
            ts.push(start + Duration::days(d) + Duration::minutes(m));
            let v = minute(m);
            for (i, x) in [v.0, v.1, v.2, v.3, v.4].into_iter().enumerate() {
                cols[i].push(x);
            }
        }
    }
    for (i, key) in [
        "pv_power",
        "ac_power",
        "load_power",
        "grid_import_power",
        "grid_export_power",
    ]
    .iter()
    .enumerate()
    {
        insert(&t, key, &ts, &cols[i]).await;
    }
    server::tiering::refresh_all(&t.pool, None, None)
        .await
        .unwrap();

    let range = format!(
        "from={}&to={}",
        start.timestamp_millis(),
        end.timestamp_millis()
    );
    let (s, body) = t.get(&format!("/api/daynight?period=day&{range}")).await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["tier"], "1m");
    assert_eq!(body["tz"], "Australia/Perth");
    assert_eq!(body["pv_threshold_w"], 50.0);
    let rows = body["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{body}");
    assert_eq!(
        rows[0]["label"],
        first.format("%Y-%m-%d").to_string(),
        "{body}"
    );
    assert_eq!(f(&rows[0]["start"]) as i64, start.timestamp_millis());
    for r in rows {
        close(f(&r["day_load"]), kwh(day_load), 0.002, "day_load");
        close(f(&r["night_load"]), kwh(night_load), 0.002, "night_load");
        close(f(&r["solar_to_home"]), kwh(solar), 0.002, "solar_to_home");
        close(f(&r["day_shortfall"]), kwh(day_imp), 0.002, "day_shortfall");
        close(
            f(&r["night_shortfall"]),
            kwh(night_imp),
            0.002,
            "night_shortfall",
        );
        close(f(&r["export"]), kwh(export), 0.002, "export");
        close(f(&r["day_hours"]), day_min as f64 / 60.0, 0.01, "day_hours");
        close(
            f(&r["night_covered_by_export_pct"]),
            (export / night_load * 100.0).min(100.0),
            0.06,
            "night_covered",
        );
        close(
            f(&r["solar_fraction_pct"]),
            solar / (day_load + night_load) * 100.0,
            0.06,
            "solar_fraction",
        );
        assert_eq!(f(&r["avg_night_w"]), 400.0);
        assert_eq!(f(&r["peak_night_w"]), 400.0);
        assert_eq!(f(&r["base_load_w"]), 400.0);
    }
    // Sanity on the synthetic data itself: ~12 h of daylight, load fully met at midday.
    assert!(day_min > 600 && day_min < 720, "{day_min}");
    let tot = &body["totals"];
    close(
        f(&tot["night_load"]),
        3.0 * kwh(night_load),
        0.005,
        "total night",
    );
    close(
        f(&tot["day_hours"]),
        3.0 * day_min as f64 / 60.0,
        0.02,
        "total day hours",
    );

    // Weeks / months add up to the same totals.
    for p in ["week", "month"] {
        let (s, w) = t.get(&format!("/api/daynight?period={p}&{range}")).await;
        assert_eq!(s, 200, "{w}");
        let sum: f64 = w["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| f(&r["total_load"]))
            .sum();
        close(sum, f(&tot["total_load"]), 0.005, p);
        close(f(&w["totals"]["export"]), f(&tot["export"]), 0.002, p);
    }

    // Profile: 24 hourly slots; midnight is night-only at 400 W, noon fully day.
    let (s, p) = t
        .get(&format!("/api/daynight/profile?bucket=60&{range}"))
        .await;
    assert_eq!(s, 200, "{p}");
    assert_eq!(p["days"], 3);
    assert_eq!(p["bucket"], 60);
    let slots = p["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 24);
    assert_eq!(slots[0]["label"], "00:00");
    assert_eq!(f(&slots[0]["load_w"]), 400.0);
    assert_eq!(f(&slots[0]["import_w"]), 400.0);
    assert_eq!(f(&slots[0]["day_fraction"]), 0.0);
    assert_eq!(f(&slots[12]["day_fraction"]), 1.0);
    assert_eq!(f(&slots[12]["solar_w"]), 800.0);
    assert_eq!(f(&slots[12]["load_w"]), 800.0);
    assert!(f(&slots[12]["export_w"]) > 1500.0);
    close(f(&slots[5]["hours"]), 3.0, 0.001, "slot hours");
    let (s, p) = t.get(&format!("/api/daynight/profile?{range}")).await;
    assert_eq!(s, 200);
    assert_eq!(p["slots"].as_array().unwrap().len(), 48);
    let (s, _) = t.get("/api/daynight/profile?bucket=7").await;
    assert_eq!(s, 400);

    // Heatmap: 3 dates × 24 hours.
    let (s, h) = t.get(&format!("/api/daynight/heatmap?{range}")).await;
    assert_eq!(s, 200, "{h}");
    assert_eq!(h["dates"].as_array().unwrap().len(), 3);
    let cells = h["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 72);
    assert_eq!(cells[2], json!([0.0, 2.0, 400.0, 400.0, 0.0]));
    assert_eq!(f(&h["max_load_w"]), 800.0);

    // CSV: header, 3 rows, total.
    let res = tower::ServiceExt::oneshot(
        t.app.clone(),
        axum::http::Request::get(format!("/api/daynight/csv?period=day&{range}"))
            .header(axum::http::header::COOKIE, &t.cookie)
            .body(axum::body::Body::empty())
            .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), 200);
    assert!(res.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/csv"));
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5, "{text}");
    assert!(lines[0].starts_with("period,start,day_load_kwh,night_load_kwh"));
    assert!(lines[4].starts_with("total,,"));

    // Settings: a higher threshold moves the dawn/dusk minutes to night.
    let (s, v) = t.get("/api/daynight/settings").await;
    assert_eq!((s.as_u16(), v), (200, json!({"pv_threshold_w": 50.0})));
    let (s, _) = t
        .call(
            "PUT",
            "/api/daynight/settings",
            Some(json!({"pv_threshold_w": -1})),
        )
        .await;
    assert_eq!(s, 400);
    let (s, v) = t
        .call(
            "PUT",
            "/api/daynight/settings",
            Some(json!({"pv_threshold_w": 1500})),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let (_, body2) = t.get(&format!("/api/daynight?period=day&{range}")).await;
    assert!(f(&body2["totals"]["day_hours"]) < f(&tot["day_hours"]) - 1.0);
    close(
        f(&body2["totals"]["total_load"]),
        f(&tot["total_load"]),
        0.002,
        "total load is unchanged by the threshold",
    );

    // Bad input.
    let (s, _) = t.get("/api/daynight?period=year").await;
    assert_eq!(s, 400);
    let (s, _) = t.get("/api/daynight?from=now&to=now-1d").await;
    assert_eq!(s, 400);
    // Defaults work with no data in most of the range.
    let (s, d) = t.get("/api/daynight").await;
    assert_eq!(s, 200, "{d}");
    assert_eq!(d["period"], "day");
}
