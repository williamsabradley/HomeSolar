mod support;

use chrono::{Duration, Utc};
use serde_json::Value;

/// Synthetic PV: a bell curve peaking at local noon, scaled per day.
fn pv(hour: f64, scale: f64) -> f64 {
    if !(6.0..=18.0).contains(&hour) {
        return 0.0;
    }
    5000.0 * scale * (-((hour - 12.0) / 2.5).powi(2)).exp()
}

const DAYS: i64 = 10;

fn scale(days_ago: i64) -> f64 {
    1.0 - 0.02 * days_ago as f64
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

#[tokio::test]
async fn forecast_endpoints() {
    let Some(t) = support::setup().await else {
        return;
    };
    let tz = common::Config::from_env().timezone;
    let now = Utc::now();
    let today = now.with_timezone(&tz).date_naive();
    let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = 'pv_power'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    // DAYS complete days plus today up to now, every 5 minutes.
    let mut ts = vec![];
    let mut vs = vec![];
    for ago in (0..=DAYS).rev() {
        let date = today - Duration::days(ago);
        let midnight = server::energy::local_midnight(tz, date).with_timezone(&Utc);
        for k in 0..288 {
            let at = midnight + Duration::minutes(5 * k);
            if at > now {
                break;
            }
            ts.push(at);
            vs.push(pv(k as f64 / 12.0, scale(ago)));
        }
    }
    sqlx::query(
        "INSERT INTO samples (ts, tag_id, value)
         SELECT t, $2, v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)",
    )
    .bind(&ts)
    .bind(id)
    .bind(&vs)
    .execute(&t.pool)
    .await
    .unwrap();
    server::tiering::refresh_all(&t.pool, None, None)
        .await
        .unwrap();

    // Ideal daily energy of the bell curve at scale 1: 5 kW · 2.5 h · √π.
    let bell_kwh = 5.0 * 2.5 * std::f64::consts::PI.sqrt();

    let (s, b) = t
        .get("/api/forecast/profile?tag=pv_power&method=week&date=today")
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["tag"], "pv_power");
    assert_eq!(b["unit"], "W");
    assert_eq!(b["bucket_min"], 15);
    assert_eq!(b["days_used"], 7);
    assert_eq!(b["date"], today.to_string());
    let pts = b["points"].as_array().unwrap();
    assert_eq!(pts.len(), 96);
    let first_t = pts[0]["t"].as_i64().unwrap();
    assert_eq!(
        first_t,
        server::energy::local_midnight(tz, today).timestamp_millis()
    );
    // Night is zero, noon near the peak; the band contains the prediction.
    assert_eq!(f(&pts[8]["predicted"]), 0.0);
    let noon = f(&pts[48]["predicted"]);
    assert!(noon > 4000.0 && noon < 5000.0, "noon {noon}");
    for p in pts {
        let (lo, pr, hi) = (f(&p["low"]), f(&p["predicted"]), f(&p["high"]));
        assert!(lo <= pr + 1e-6 && pr <= hi + 1e-6, "{p}");
    }
    // Week mean scale: days 1..7 ago.
    let week_scale = (1..=7).map(scale).sum::<f64>() / 7.0;
    let kwh = f(&b["predicted_kwh"]);
    assert!(
        (kwh - bell_kwh * week_scale).abs() < 0.5,
        "kwh {kwh} vs {}",
        bell_kwh * week_scale
    );
    // Elapsed buckets have actual values, future ones do not.
    let now_ms = now.timestamp_millis();
    for p in pts {
        let t0 = p["t"].as_i64().unwrap();
        if t0 + 15 * 60_000 <= now_ms - 60_000 {
            assert!(p["actual"].is_number(), "{p}");
        } else if t0 > now_ms {
            assert!(p["actual"].is_null(), "{p}");
        }
    }
    let so_far = f(&b["actual_kwh_so_far"]);
    let rem = f(&b["remaining_predicted_kwh"]);
    assert!(so_far >= 0.0 && rem >= 0.0 && rem <= kwh + 1e-6);

    // Tomorrow: predictions only.
    let (s, b) = t
        .get("/api/forecast/profile?tag=pv_power&method=week&date=tomorrow")
        .await;
    assert_eq!(s, 200, "{b}");
    assert!(b["points"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["actual"].is_null()));
    assert!(b["actual_kwh_so_far"].is_null());
    assert_eq!(b["predicted_kwh"], b["remaining_predicted_kwh"]);

    // Every method; days used reflect the history available.
    for (m, used) in [
        ("yesterday", 1),
        ("week", 7),
        ("month", DAYS),
        ("weekday", 1),
        ("blend", DAYS),
    ] {
        let (s, b) = t
            .get(&format!("/api/forecast/profile?tag=pv_power&method={m}"))
            .await;
        assert_eq!(s, 200, "{m}: {b}");
        assert_eq!(b["days_used"], used, "{m}");
        assert!(f(&b["predicted_kwh"]) > 10.0, "{m}: {b}");
    }
    let (_, b) = t
        .get("/api/forecast/profile?tag=pv_power&method=yesterday")
        .await;
    assert!((f(&b["predicted_kwh"]) - bell_kwh * scale(1)).abs() < 0.5);

    // Other bucket sizes; a non-power tag has no energy figures.
    for (bucket, n) in [(5, 288), (30, 48), (60, 24)] {
        let (s, b) = t
            .get(&format!("/api/forecast/profile?tag=pv_power&bucket={bucket}"))
            .await;
        assert_eq!(s, 200, "{b}");
        assert_eq!(b["points"].as_array().unwrap().len(), n);
        assert!((f(&b["predicted_kwh"]) - bell_kwh * week_scale).abs() < 0.6);
    }
    let (s, b) = t.get("/api/forecast/profile?tag=inverter_temp").await;
    assert_eq!(s, 200);
    assert_eq!(b["days_used"], 0);
    assert!(b["predicted_kwh"].is_null());

    // Bad input.
    for q in [
        "method=nope",
        "bucket=7",
        "date=someday",
        "tag=no_such_tag",
    ] {
        let (s, _) = t.get(&format!("/api/forecast/profile?{q}")).await;
        assert_eq!(s, 400, "{q}");
    }

    // Backtest: PV grows by 2 %/day towards today, so "yesterday" is the most accurate.
    let (s, b) = t
        .get("/api/forecast/accuracy?tag=pv_power&days=7")
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["total_unit"], "kWh");
    let methods = b["methods"].as_array().unwrap();
    assert_eq!(methods.len(), 5);
    assert_eq!(b["best"], "yesterday");
    let y = &methods[0];
    assert_eq!(y["method"], "yesterday");
    assert_eq!(y["best"], true);
    // Day 10 ago has no history before it.
    assert_eq!(y["days_evaluated"], 7);
    assert!(f(&y["mae"]) > 0.0 && f(&y["bias"]) < 0.0);
    let mape = f(&y["mape_pct"]);
    assert!(mape > 1.0 && mape < 3.0, "mape {mape}");
    assert_eq!(y["daily"].as_array().unwrap().len(), 7);
    assert!(methods.iter().filter(|m| m["best"] == true).count() == 1);

    // Daily energy forecast (no counters inserted: shape only).
    let (s, b) = t
        .get("/api/forecast/daily?field=generation&method=week&days=7")
        .await;
    assert_eq!(s, 200, "{b}");
    let days = b["days"].as_array().unwrap();
    assert_eq!(days.len(), 7);
    assert_eq!(days[0]["date"], today.to_string());
    let (s, _) = t.get("/api/forecast/daily?field=battery").await;
    assert_eq!(s, 400);
    let (s, _) = t.get("/api/forecast/daily?days=0").await;
    assert_eq!(s, 400);
}

#[tokio::test]
async fn forecast_daily_from_counters() {
    let Some(t) = support::setup().await else {
        return;
    };
    let tz = common::Config::from_env().timezone;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = 'gen_total'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    // A lifetime counter growing by 10 + i kWh on the day i days ago (end-of-day readings
    // plus a reading just after midnight).
    let mut ts = vec![];
    let mut vs = vec![];
    let mut total = 1000.0;
    for ago in (1..=8).rev() {
        let date = today - Duration::days(ago);
        let m = server::energy::local_midnight(tz, date).with_timezone(&Utc);
        ts.push(m + Duration::minutes(5));
        vs.push(total);
        total += 10.0 + ago as f64;
        ts.push(m + Duration::hours(23) + Duration::minutes(30));
        vs.push(total);
    }
    sqlx::query(
        "INSERT INTO samples (ts, tag_id, value)
         SELECT t, $2, v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)",
    )
    .bind(&ts)
    .bind(id)
    .bind(&vs)
    .execute(&t.pool)
    .await
    .unwrap();
    server::tiering::refresh_all(&t.pool, None, None)
        .await
        .unwrap();
    let (s, b) = t
        .get("/api/forecast/daily?field=generation&method=yesterday&days=3")
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["days_used"], 1);
    let days = b["days"].as_array().unwrap();
    assert_eq!(days.len(), 3);
    assert!((f(&days[1]["predicted"]) - 11.0).abs() < 1e-6, "{b}");
    let (_, b) = t
        .get("/api/forecast/daily?field=generation&method=week&days=2")
        .await;
    // Mean of 11..17 = 14.
    assert!((f(&b["days"][0]["predicted"]) - 14.0).abs() < 1e-6, "{b}");
    assert!(f(&b["days"][0]["low"]) <= 14.0 && f(&b["days"][0]["high"]) >= 14.0);
}
