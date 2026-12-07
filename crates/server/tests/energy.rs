mod support;

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde_json::Value;

const TZ: &str = "Australia/Perth";

/// Per-day energies (kWh) for days D0..D0+5; day D0-1 gives the lifetime counters a reference.
const GEN: [f64; 7] = [5.0, 10.0, 12.0, 8.0, 15.0, 9.0, 11.0];
const LOAD: f64 = 20.0;
const IMPORT: f64 = 10.0;
const EXPORT: f64 = 5.0;

async fn insert(t: &support::TestApp, key: &str, pts: &[(DateTime<Utc>, f64)]) {
    let id: i32 = sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
        .bind(key)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let ts: Vec<DateTime<Utc>> = pts.iter().map(|p| p.0).collect();
    let vs: Vec<f64> = pts.iter().map(|p| p.1).collect();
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
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

#[tokio::test]
async fn energy_reports() {
    let Some(t) = support::setup().await else {
        return;
    };
    let tz: Tz = TZ.parse().unwrap();
    let today = Utc::now().with_timezone(&tz).date_naive();
    let d0 = today - Duration::days(10);
    let day = |i: usize| d0 + Duration::days(i as i64 - 1); // index 0 = D0-1

    // Samples every 30 min. Generation/import/export accrue linearly 08:00-16:00 local, load
    // all day long (so a day's max is exactly the end-of-day value).
    let mut gen_total = vec![];
    let mut gen_today = vec![];
    let mut load_total = vec![];
    let mut import_total = vec![];
    let mut export_total = vec![];
    let mut ac_power = vec![];
    let (mut g_base, mut l_base, mut i_base, mut e_base) = (1000.0, 5000.0, 300.0, 200.0);
    for (i, gen) in GEN.iter().enumerate() {
        let date = day(i);
        let midnight = server::energy::local_midnight(tz, date).with_timezone(&Utc);
        // Clock-skewed daily counter: yesterday's total is still shown right at midnight.
        if i > 0 {
            gen_today.push((midnight, GEN[i - 1]));
        }
        for k in 1..48 {
            let ts = midnight + Duration::minutes(30 * k);
            let h = k as f64 / 2.0;
            let sun = ((h - 8.0) / 8.0).clamp(0.0, 1.0);
            let all = k as f64 / 47.0;
            // Day D0+3 (i = 4): the lifetime counters have a gap, the daily counter does not.
            if i != 4 {
                gen_total.push((ts, g_base + gen * sun));
                load_total.push((ts, l_base + LOAD * all));
            }
            gen_today.push((ts, gen * sun));
            import_total.push((ts, i_base + IMPORT * all));
            export_total.push((ts, e_base + EXPORT * sun));
            ac_power.push((ts, if k == 24 { 1000.0 * i as f64 } else { 100.0 }));
        }
        g_base += gen;
        l_base += LOAD;
        i_base += IMPORT;
        e_base += EXPORT;
    }
    insert(&t, "gen_total", &gen_total).await;
    insert(&t, "gen_today", &gen_today).await;
    insert(&t, "load_total", &load_total).await;
    insert(&t, "import_total", &import_total).await;
    insert(&t, "export_total", &export_total).await;
    insert(&t, "ac_power", &ac_power).await;
    server::tiering::refresh_all(&t.pool, None, None)
        .await
        .unwrap();

    let last = day(GEN.len() - 1);
    let (s, body) = t
        .get(&format!(
            "/api/energy?period=day&from={d0}&to={last}&tz={TZ}"
        ))
        .await;
    assert_eq!(s, 200, "{body}");
    assert_eq!(body["period"], "day");
    assert_eq!(body["tz"], TZ);
    let rows = body["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 6, "{body}");
    for (j, r) in rows.iter().enumerate() {
        let i = j + 1;
        assert_eq!(r["date"], day(i).to_string());
        assert_eq!(
            r["start"],
            format!("{}T00:00:00+08:00", day(i)),
            "local midnight"
        );
        // Gap day and the day after take the daily counter; the rest the lifetime counter.
        assert_eq!(num(&r["generation"]), Some(GEN[i]), "gen day {i}: {r}");
        // Load has no daily counter: unknown on the gap day, the resuming day holds both.
        let load = match i {
            4 => None,
            5 => Some(2.0 * LOAD),
            _ => Some(LOAD),
        };
        assert_eq!(num(&r["consumption"]), load, "load day {i}");
        assert_eq!(num(&r["import"]), Some(IMPORT));
        assert_eq!(num(&r["export"]), Some(EXPORT));
        assert!(r["charge"].is_null() && r["discharge"].is_null());
        assert_eq!(num(&r["self_consumption_kwh"]), Some(GEN[i] - EXPORT));
        let sc = ((GEN[i] - EXPORT) / GEN[i] * 1000.0).round() / 10.0;
        assert_eq!(num(&r["self_consumption_pct"]), Some(sc));
        if let Some(l) = load {
            let ss = ((l - IMPORT) / l * 1000.0).round() / 10.0;
            assert_eq!(num(&r["self_sufficiency_pct"]), Some(ss));
        } else {
            assert!(r["self_sufficiency_pct"].is_null());
        }
        assert_eq!(num(&r["peak_power_w"]), Some(1000.0 * i as f64));
    }
    let gen_sum: f64 = GEN[1..].iter().sum();
    let tot = &body["totals"];
    assert_eq!(num(&tot["generation"]), Some(gen_sum));
    assert_eq!(num(&tot["consumption"]), Some(6.0 * LOAD));
    assert_eq!(num(&tot["import"]), Some(6.0 * IMPORT));
    assert_eq!(num(&tot["self_sufficiency_pct"]), Some(50.0));
    assert_eq!(num(&tot["peak_power_w"]), Some(6000.0));

    // Weeks start on Monday and sum their days.
    let (s, body) = t
        .get(&format!(
            "/api/energy?period=week&from={d0}&to={last}&tz={TZ}"
        ))
        .await;
    assert_eq!(s, 200, "{body}");
    let rows = body["rows"].as_array().unwrap();
    let mut total = 0.0;
    for r in rows {
        let start: NaiveDate = r["date"].as_str().unwrap().parse().unwrap();
        assert_eq!(start.weekday(), chrono::Weekday::Mon);
        let expect: f64 = (0..GEN.len())
            .filter(|&i| day(i) >= start && day(i) < start + Duration::days(7))
            .map(|i| GEN[i])
            .sum();
        let got = num(&r["generation"]).unwrap_or(0.0);
        assert!(
            (got - expect).abs() < 1e-9,
            "week {start}: {got} vs {expect}"
        );
        total += got;
    }
    // The first week may also hold day D0-1 (its first data: the within-day increase).
    let since = |from: NaiveDate| -> f64 {
        (0..GEN.len())
            .filter(|&i| day(i) >= from)
            .map(|i| GEN[i])
            .sum()
    };
    let week_start = d0 - Duration::days(d0.weekday().num_days_from_monday() as i64);
    assert!((total - since(week_start)).abs() < 1e-9);
    assert_eq!(num(&body["totals"]["generation"]), Some(since(week_start)));

    // Months: the first row starts on the 1st; totals match.
    let (s, body) = t
        .get(&format!(
            "/api/energy?period=month&from={d0}&to={last}&tz={TZ}"
        ))
        .await;
    assert_eq!(s, 200, "{body}");
    let rows = body["rows"].as_array().unwrap();
    assert_eq!(rows[0]["date"], d0.with_day(1).unwrap().to_string());
    assert_eq!(
        num(&body["totals"]["generation"]),
        Some(since(d0.with_day(1).unwrap()))
    );

    // Defaults: the last 31 days, ending today.
    let (s, body) = t.get(&format!("/api/energy?tz={TZ}")).await;
    assert_eq!(s, 200, "{body}");
    let rows = body["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 31);
    assert_eq!(rows[30]["date"], today.to_string());
    assert!(rows[30]["generation"].is_null());

    // CSV: header, one line per day and a totals line.
    let req = axum::http::Request::get(format!(
        "/api/energy/csv?period=day&from={d0}&to={last}&tz={TZ}"
    ))
    .header(axum::http::header::COOKIE, &t.cookie)
    .body(axum::body::Body::empty())
    .unwrap();
    let res = tower::ServiceExt::oneshot(t.app.clone(), req)
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let cd = res.headers()[axum::http::header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .to_string();
    assert!(cd.starts_with("attachment;") && cd.contains(".csv"), "{cd}");
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    let csv = String::from_utf8(bytes.to_vec()).unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines.len(), 8, "{csv}");
    assert!(lines[0].starts_with("date,start,end,generation_kwh,consumption_kwh"));
    assert!(lines
        .iter()
        .all(|l| l.split(',').count() == lines[0].split(',').count()));
    assert!(lines[1].starts_with(&format!("{d0},")));
    assert!(lines[7].starts_with("total,"));
    let cols: Vec<&str> = lines[1].split(',').collect();
    assert_eq!(cols[3], GEN[1].to_string());
    assert_eq!(cols[7], ""); // charge: no data

    // Summary: rows for each span, lifetime from the latest counter readings.
    sqlx::query(
        "INSERT INTO tag_latest (tag_id, ts, value)
         SELECT id, now(), 1234.5 FROM tags WHERE key = 'gen_total'",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    let (s, body) = t.get(&format!("/api/energy/summary?tz={TZ}")).await;
    assert_eq!(s, 200, "{body}");
    for k in ["today", "yesterday", "week", "month", "year"] {
        assert!(body[k]["start"].is_string(), "{k}: {body}");
    }
    assert_eq!(body["today"]["date"], today.to_string());
    assert_eq!(num(&body["lifetime"]["generation"]), Some(1234.5));
    assert!(body["lifetime"]["consumption"].is_null());
    let year_gen = num(&body["year"]["generation"]).unwrap_or(0.0);
    let in_year: f64 = (0..GEN.len())
        .filter(|&i| day(i).year() == today.year())
        .map(|i| GEN[i])
        .sum();
    assert!((year_gen - in_year).abs() < 1e-9, "{year_gen} vs {in_year}");

    // Bad input.
    let (s, _) = t.get("/api/energy?period=fortnight").await;
    assert_eq!(s, 400);
    let (s, _) = t.get("/api/energy?tz=Mars/Base").await;
    assert_eq!(s, 400);
    let (s, _) = t.get("/api/energy?from=2026-02-01&to=2026-01-01").await;
    assert_eq!(s, 400);
}
