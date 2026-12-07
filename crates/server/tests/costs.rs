//! Unit 15: costs & savings against synthetic 1-minute data.
mod support;

use axum::http::StatusCode;
use chrono::{Duration, NaiveDate, Utc};
use serde_json::{json, Value};

/// Load 1 kW all day; inverter 3 kW 09:00–17:00 local; import/export consistent.
async fn insert_days(t: &support::TestApp, tz: chrono_tz::Tz, days: &[NaiveDate]) {
    let keys = [
        "load_power",
        "ac_power",
        "grid_import_power",
        "grid_export_power",
    ];
    for key in keys {
        let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
            .bind(key)
            .fetch_one(&t.pool)
            .await
            .unwrap();
        let mut ts = vec![];
        let mut vals = vec![];
        for d in days {
            let start = server::routes::costs::local_midnight(tz, *d);
            for m in 0..1440i64 {
                let sun = (9 * 60..17 * 60).contains(&m);
                let v = match key {
                    "load_power" => 1000.0,
                    "ac_power" => {
                        if sun {
                            3000.0
                        } else {
                            0.0
                        }
                    }
                    "grid_import_power" => {
                        if sun {
                            0.0
                        } else {
                            1000.0
                        }
                    }
                    _ => {
                        if sun {
                            2000.0
                        } else {
                            0.0
                        }
                    }
                };
                ts.push(start + Duration::minutes(m));
                vals.push(v);
            }
        }
        sqlx::query("INSERT INTO samples (ts, tag_id, value) SELECT x.t, $2, x.v FROM UNNEST($1::timestamptz[], $3::float8[]) AS x(t, v)")
            .bind(&ts)
            .bind(id)
            .bind(&vals)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    server::tiering::refresh_all(&t.pool, None, None)
        .await
        .unwrap();
}

fn f(v: &Value, k: &str) -> f64 {
    v[k].as_f64()
        .unwrap_or_else(|| panic!("{k} missing in {v}"))
}

#[tokio::test]
async fn costs_end_to_end() {
    let Some(t) = support::setup().await else {
        return;
    };
    let tz = common::Config::from_env().timezone;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let days: Vec<NaiveDate> = (2..=4).rev().map(|k| today - Duration::days(k)).collect();
    insert_days(&t, tz, &days).await;

    // Default tariff and presets.
    let (s, tariff) = t.get("/api/costs/tariff").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(f(&tariff, "supply_c_per_day"), 119.24);
    assert_eq!(tariff["export_daily_cap_kwh"], json!(50.0));
    let (_, presets) = t.get("/api/costs/presets").await;
    let ids: Vec<&str> = presets
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    for id in [
        "synergy_a1",
        "synergy_debs",
        "custom_tou",
        "synergy_midday_saver",
        "synergy_ev_add_on",
    ] {
        assert!(ids.contains(&id), "{id}");
    }

    let from = server::routes::costs::local_midnight(tz, days[0]).to_rfc3339();
    let to = server::routes::costs::local_midnight(tz, today - Duration::days(1)).to_rfc3339();
    let q = format!("period=day&from={}&to={}", urlencode(&from), urlencode(&to));
    let (s, r) = t.get(&format!("/api/costs?{q}")).await;
    assert_eq!(s, StatusCode::OK, "{r}");
    let rows = r["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        // 16 kWh import × 33.26c = 5.3216; credit 4 kWh × 10c + 12 kWh × 2c = 0.64.
        assert_eq!(f(row, "import_kwh"), 16.0);
        assert_eq!(f(row, "export_kwh"), 16.0);
        assert_eq!(f(row, "load_kwh"), 24.0);
        assert_eq!(f(row, "solar_to_home_kwh"), 8.0);
        assert_eq!(f(row, "import_cost"), 5.32);
        assert_eq!(f(row, "supply_cost"), 1.19);
        assert_eq!(f(row, "export_credit"), 0.64);
        assert_eq!(f(row, "net_cost"), 5.87);
        assert_eq!(f(row, "without_solar_cost"), 9.17);
        assert_eq!(f(row, "savings"), 3.30);
        assert_eq!(f(row, "avoided_import"), 2.66);
        assert_eq!(f(row, "export_peak_kwh"), 4.0);
    }
    // 3 × 587.40c = 17.622 → 17.62
    assert_eq!(f(&r["totals"], "net_cost"), 17.62);
    assert_eq!(f(&r["totals"], "savings"), 9.90);
    assert_eq!(r["insight"]["peak_export_share_pct"], json!(25.0));

    // Month rows cover the same data.
    let (s, r) = t.get("/api/costs?period=month").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(f(&r["totals"], "import_kwh"), 48.0);

    // CSV.
    let res = get_raw(&t, &format!("/api/costs/csv?{q}")).await;
    assert!(res.starts_with("start,label,days,import_kwh"), "{res}");
    assert_eq!(res.lines().count(), 5);
    assert!(res.lines().last().unwrap().contains(",total,3,48,"));

    // Forecast: three identical days in the last week.
    let (s, fc) = t.get("/api/costs/forecast?method=week&days=7").await;
    assert_eq!(s, StatusCode::OK, "{fc}");
    assert_eq!(fc["days_used"], json!(3));
    assert_eq!(fc["days"].as_array().unwrap().len(), 7);
    assert_eq!(f(&fc["days"][0], "net_cost"), 5.87, "{fc}");
    assert_eq!(f(&fc["days"][0]["band"], "net_cost_high"), 5.87, "{fc}");
    assert_eq!(f(&fc["days"][0]["band"], "net_cost_low"), 5.87, "{fc}");
    let (s, fc) = t.get("/api/costs/forecast?method=yesterday").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(fc["days_used"], json!(0));
    assert!(fc["message"].is_string());
    let (s, _) = t.get("/api/costs/forecast?method=bogus").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    // Compare: 3 days → low confidence; EV Add On is cheapest for this load shape.
    let (s, cmp) = t
        .get(&format!(
            "/api/costs/compare?from={}&to={}",
            urlencode(&from),
            urlencode(&to)
        ))
        .await;
    assert_eq!(s, StatusCode::OK, "{cmp}");
    assert_eq!(cmp["days_used"], json!(3));
    assert_eq!(cmp["low_confidence"], json!(true));
    let plans = cmp["plans"].as_array().unwrap();
    assert_eq!(plans[0]["id"], json!("current"));
    assert_eq!(f(&plans[0], "annual_net_cost"), 2144.01);
    let cheapest: Vec<&str> = plans
        .iter()
        .filter(|p| p["cheapest"] == json!(true))
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(cheapest, vec!["synergy_ev_add_on"]);

    // Export cap: 5 kWh/day → only the first 5 kWh (09:00–11:30 at 2c) are credited.
    let mut capped = tariff.clone();
    capped["export_daily_cap_kwh"] = json!(5.0);
    let (s, _) = t.call("PUT", "/api/costs/tariff", Some(capped)).await;
    assert_eq!(s, StatusCode::OK);
    let (_, r) = t.get(&format!("/api/costs?{q}")).await;
    assert_eq!(f(&r["rows"][0], "export_credit"), 0.10);
    assert_eq!(f(&r["rows"][0], "export_kwh"), 16.0);

    // Validation.
    let mut gap = tariff.clone();
    gap["import_periods"][0]["end"] = json!("07:00");
    let (s, e) = t.call("PUT", "/api/costs/tariff", Some(gap)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(
        e["error"].as_str().unwrap().contains("Mon 07:00–24:00"),
        "{e}"
    );
    let mut bad_rate = tariff.clone();
    bad_rate["import_periods"][0]["c_per_kwh"] = json!(-3);
    let (s, _) = t.call("PUT", "/api/costs/tariff", Some(bad_rate)).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t
        .call("PUT", "/api/costs/tariff", Some(json!({"plan_name": "x"})))
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _) = t.get("/api/costs?period=fortnight").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    // The cap tariff is still stored.
    let (_, cur) = t.get("/api/costs/tariff").await;
    assert_eq!(cur["export_daily_cap_kwh"], json!(5.0));
}

fn urlencode(s: &str) -> String {
    s.replace('+', "%2B").replace(':', "%3A")
}

async fn get_raw(t: &support::TestApp, path: &str) -> String {
    use tower::ServiceExt;
    let req = axum::http::Request::get(path)
        .header(axum::http::header::COOKIE, &t.cookie)
        .body(axum::body::Body::empty())
        .unwrap();
    let res = t.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let b = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    String::from_utf8(b.to_vec()).unwrap()
}
