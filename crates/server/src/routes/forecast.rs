//! Unit 13 (forecasting): profile, daily-energy and backtest endpoints. The logic lives in
//! `crate::forecast`.
use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use super::util::resolve_tags;
use crate::energy;
use crate::forecast::{self as fc, Method, Score, Slot};
use crate::{AppError, AppResult, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/forecast/profile", get(get_profile))
        .route("/forecast/daily", get(get_daily))
        .route("/forecast/accuracy", get(get_accuracy))
}

fn method(s: Option<&str>) -> AppResult<Method> {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(Method::Week),
        Some(m) => Method::parse(m).ok_or_else(|| {
            AppError::BadRequest(format!(
                "method must be yesterday|week|month|weekday|blend, not {m:?}"
            ))
        }),
    }
}

fn bucket(b: Option<u32>) -> AppResult<u32> {
    let b = b.unwrap_or(15);
    if fc::BUCKETS.contains(&b) {
        Ok(b)
    } else {
        Err(AppError::BadRequest(format!(
            "bucket must be one of 5, 15, 30, 60 (minutes), not {b}"
        )))
    }
}

fn int_param(v: Option<i64>, default: i64, min: i64, max: i64, name: &str) -> AppResult<i64> {
    let v = v.unwrap_or(default);
    if (min..=max).contains(&v) {
        Ok(v)
    } else {
        Err(AppError::BadRequest(format!(
            "{name} must be {min}..{max}, not {v}"
        )))
    }
}

/// `today`, `tomorrow`, `yesterday` or a local date `YYYY-MM-DD`.
pub fn parse_target(s: Option<&str>, today: NaiveDate) -> AppResult<NaiveDate> {
    let s = s.map(str::trim).unwrap_or("");
    let d = match s {
        "" | "today" => today,
        "tomorrow" => today + Duration::days(1),
        "yesterday" => today - Duration::days(1),
        _ => s
            .parse::<NaiveDate>()
            .map_err(|_| AppError::BadRequest(format!("bad date {s:?}")))?,
    };
    if (d - today).num_days().abs() > 366 * 20 {
        return Err(AppError::BadRequest("date out of range".into()));
    }
    Ok(d)
}

#[derive(Deserialize)]
pub struct ProfileQuery {
    pub tag: Option<String>,
    pub method: Option<String>,
    pub date: Option<String>,
    pub bucket: Option<u32>,
}

#[derive(Serialize)]
pub struct Point {
    /// Epoch ms of the local bucket start.
    pub t: i64,
    pub predicted: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
    pub actual: Option<f64>,
}

#[derive(Serialize)]
pub struct ProfileResponse {
    pub tag: String,
    pub name: String,
    pub unit: String,
    pub method: Method,
    pub date: NaiveDate,
    pub tz: String,
    pub bucket_min: u32,
    pub days_used: usize,
    pub dates_used: Vec<NaiveDate>,
    /// Days of history the method looks back over.
    pub window_days: i64,
    pub points: Vec<Point>,
    pub predicted_kwh: Option<f64>,
    pub actual_kwh_so_far: Option<f64>,
    pub remaining_predicted_kwh: Option<f64>,
}

fn round(v: Option<f64>, dp: i32) -> Option<f64> {
    let k = 10f64.powi(dp);
    v.map(|x| (x * k).round() / k)
}

/// Build the response points and energy figures. Pure, so it is unit-tested. Each bucket
/// lasts until the next one starts (or `day_end`), so DST days integrate over their real length.
pub fn assemble(
    slots: &[Slot],
    actual: Option<&fc::Profile>,
    day: &[(usize, DateTime<Utc>)],
    day_end: DateTime<Utc>,
    now: DateTime<Utc>,
    factor: Option<f64>,
) -> (Vec<Point>, Option<f64>, Option<f64>, Option<f64>) {
    let mut points = Vec::with_capacity(day.len());
    // Energy sums in unit·hours.
    let (mut pred, mut act, mut rem) = (0.0, 0.0, 0.0);
    let mut any_pred = false;
    let mut started = false;
    for (k, &(i, t)) in day.iter().enumerate() {
        let end = day.get(k + 1).map_or(day_end, |x| x.1);
        let hours = (end - t).num_milliseconds() as f64 / 3_600_000.0;
        let s = slots.get(i).copied().unwrap_or_default();
        let a = if t <= now {
            actual.and_then(|p| p.get(i).copied().flatten())
        } else {
            None
        };
        // Fraction of this bucket already elapsed.
        let frac = if end > t {
            ((now - t).num_milliseconds() as f64 / (end - t).num_milliseconds() as f64)
                .clamp(0.0, 1.0)
        } else {
            1.0
        };
        started |= frac > 0.0;
        if let Some(p) = s.predicted {
            any_pred = true;
            pred += p * hours;
            rem += p * hours * (1.0 - frac);
        }
        if let Some(a) = a {
            act += a * hours * frac;
        }
        points.push(Point {
            t: t.timestamp_millis(),
            predicted: round(s.predicted, 3),
            low: round(s.low, 3),
            high: round(s.high, 3),
            actual: round(a, 3),
        });
    }
    let Some(k) = factor else {
        return (points, None, None, None);
    };
    let kwh = |v: f64| round(Some(v * k), 3);
    (
        points,
        if any_pred { kwh(pred) } else { None },
        if started { kwh(act) } else { None },
        if any_pred { kwh(rem) } else { None },
    )
}

async fn get_profile(
    State(st): State<AppState>,
    Query(q): Query<ProfileQuery>,
) -> AppResult<Json<ProfileResponse>> {
    let tz = st.cfg.timezone;
    let tag = resolve_tags(&st.pool, q.tag.as_deref().unwrap_or("pv_power"))
        .await?
        .remove(0);
    let method = method(q.method.as_deref())?;
    let bucket_min = bucket(q.bucket)?;
    let now = Utc::now();
    let today = now.with_timezone(&tz).date_naive();
    let target = parse_target(q.date.as_deref(), today)?;
    let asof = target.min(today);
    let first = asof - Duration::days(method.window());
    // History days before `asof` must be complete; the target day itself may be partial.
    let hist = fc::load_history(&st.pool, tag.id, tz, bucket_min, first, asof, asof).await?;
    let n = fc::slots_per_day(bucket_min);
    let f = fc::forecast(method, target, asof, &hist, n);
    let day = fc::day_slots(tz, target, bucket_min);
    let day_end = energy::local_midnight(tz, target + Duration::days(1)).with_timezone(&Utc);
    let actual = (target <= today).then(|| hist.get(&target)).flatten();
    let factor = fc::energy_factor(&tag.unit);
    let (points, predicted_kwh, actual_kwh_so_far, remaining_predicted_kwh) =
        assemble(&f.slots, actual, &day, day_end, now, factor);
    Ok(Json(ProfileResponse {
        tag: tag.key,
        name: tag.name,
        unit: tag.unit,
        method,
        date: target,
        tz: tz.name().to_string(),
        bucket_min,
        days_used: f.days.len(),
        dates_used: f.days,
        window_days: method.window(),
        points,
        predicted_kwh,
        actual_kwh_so_far,
        remaining_predicted_kwh,
    }))
}

#[derive(Deserialize)]
pub struct DailyQuery {
    pub field: Option<String>,
    pub method: Option<String>,
    pub days: Option<i64>,
}

#[derive(Serialize)]
pub struct DailyPoint {
    pub date: NaiveDate,
    pub predicted: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
    /// Energy so far (today only).
    pub actual: Option<f64>,
}

#[derive(Serialize)]
pub struct DailyResponse {
    pub field: String,
    pub method: Method,
    pub tz: String,
    pub days_used: usize,
    pub window_days: i64,
    pub days: Vec<DailyPoint>,
}

async fn get_daily(
    State(st): State<AppState>,
    Query(q): Query<DailyQuery>,
) -> AppResult<Json<DailyResponse>> {
    let tz = st.cfg.timezone;
    let field = q.field.as_deref().map(str::trim).unwrap_or("generation");
    let idx = ["generation", "consumption", "import", "export"]
        .iter()
        .position(|f| *f == field)
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "field must be generation|consumption|import|export, not {field:?}"
            ))
        })?;
    let method = method(q.method.as_deref())?;
    let n_days = int_param(q.days, 7, 1, 31, "days")?;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let src = energy::sources(&st.pool).await?;
    let first = today - Duration::days(method.window());
    let rows = energy::days(&st.pool, &src, tz, first, today).await?;
    let mut hist = fc::History::new();
    let mut actual_today = None;
    for r in rows {
        if r.date < today {
            if let Some(v) = r.vals[idx] {
                hist.insert(r.date, vec![Some(v)]);
            }
        } else if r.date == today {
            actual_today = r.vals[idx];
        }
    }
    let mut days_used = 0;
    let days = (0..n_days)
        .map(|i| {
            let date = today + Duration::days(i);
            let f = fc::forecast(method, date, today, &hist, 1);
            days_used = days_used.max(f.days.len());
            let s = f.slots[0];
            DailyPoint {
                date,
                predicted: round(s.predicted, 3),
                low: round(s.low, 3),
                high: round(s.high, 3),
                actual: if i == 0 { round(actual_today, 3) } else { None },
            }
        })
        .collect();
    Ok(Json(DailyResponse {
        field: field.to_string(),
        method,
        tz: tz.name().to_string(),
        days_used,
        window_days: method.window(),
        days,
    }))
}

#[derive(Deserialize)]
pub struct AccuracyQuery {
    pub tag: Option<String>,
    pub days: Option<i64>,
    pub bucket: Option<u32>,
}

#[derive(Serialize)]
pub struct MethodScore {
    #[serde(flatten)]
    pub score: Score,
    pub best: bool,
}

#[derive(Serialize)]
pub struct AccuracyResponse {
    pub tag: String,
    pub unit: String,
    pub tz: String,
    pub bucket_min: u32,
    pub days: i64,
    /// Unit of the daily totals in `daily` (`kWh`, or the tag's unit for a daily mean).
    pub total_unit: String,
    pub best: Option<Method>,
    pub methods: Vec<MethodScore>,
}

async fn get_accuracy(
    State(st): State<AppState>,
    Query(q): Query<AccuracyQuery>,
) -> AppResult<Json<AccuracyResponse>> {
    let tz = st.cfg.timezone;
    let tag = resolve_tags(&st.pool, q.tag.as_deref().unwrap_or("pv_power"))
        .await?
        .remove(0);
    let n_days = int_param(q.days, 14, 1, 60, "days")?;
    let bucket_min = bucket(q.bucket)?;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let window = Method::ALL.iter().map(|m| m.window()).max().unwrap_or(30);
    let first = today - Duration::days(n_days + window);
    let last = today - Duration::days(1);
    let hist = fc::load_history(&st.pool, tag.id, tz, bucket_min, first, last, today).await?;
    let days: Vec<NaiveDate> = (1..=n_days).map(|i| today - Duration::days(i)).collect();
    let n = fc::slots_per_day(bucket_min);
    let factor = fc::energy_factor(&tag.unit);
    let scores: Vec<Score> = Method::ALL
        .iter()
        .map(|&m| fc::backtest(m, &days, &hist, n, bucket_min, factor))
        .map(|mut s| {
            s.mae = round(s.mae, 3);
            s.bias = round(s.bias, 3);
            s.mape_pct = round(s.mape_pct, 2);
            for d in &mut s.daily {
                d.predicted = round(Some(d.predicted), 3).unwrap_or(0.0);
                d.actual = round(Some(d.actual), 3).unwrap_or(0.0);
            }
            s.daily.reverse(); // oldest first
            s
        })
        .collect();
    let best = fc::best(&scores);
    Ok(Json(AccuracyResponse {
        tag: tag.key,
        total_unit: if factor.is_some() {
            "kWh".into()
        } else {
            tag.unit.clone()
        },
        unit: tag.unit,
        tz: tz.name().to_string(),
        bucket_min,
        days: n_days,
        best,
        methods: scores
            .into_iter()
            .map(|s| MethodScore {
                best: Some(s.method) == best,
                score: s,
            })
            .collect(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Tz;

    #[test]
    fn targets() {
        let t: NaiveDate = "2026-12-07".parse().unwrap();
        assert_eq!(parse_target(None, t).unwrap(), t);
        assert_eq!(
            parse_target(Some("tomorrow"), t).unwrap(),
            "2026-12-08".parse::<NaiveDate>().unwrap()
        );
        assert_eq!(
            parse_target(Some("2026-01-02"), t).unwrap(),
            "2026-01-02".parse::<NaiveDate>().unwrap()
        );
        assert!(parse_target(Some("soon"), t).is_err());
        assert!(bucket(Some(7)).is_err());
        assert_eq!(bucket(None).unwrap(), 15);
        assert!(method(Some("x")).is_err());
    }

    #[test]
    fn assemble_energy_split() {
        let tz: Tz = "Australia/Perth".parse().unwrap();
        let date: NaiveDate = "2026-12-07".parse().unwrap();
        let day = fc::day_slots(tz, date, 60);
        let slots = vec![
            Slot {
                predicted: Some(1000.0),
                low: Some(900.0),
                high: Some(1100.0),
            };
            24
        ];
        let actual: fc::Profile = (0..24).map(|i| (i <= 10).then_some(2000.0)).collect();
        // Halfway through the 10:00 bucket.
        let now = day[10].1 + Duration::minutes(30);
        let end = day[23].1 + Duration::hours(1);
        let (pts, pred, act, rem) = assemble(&slots, Some(&actual), &day, end, now, Some(0.001));
        assert_eq!(pts.len(), 24);
        assert_eq!(pred, Some(24.0));
        assert_eq!(act, Some(21.0)); // 10 full hours + half of the 11th at 2 kW
        assert_eq!(rem, Some(13.5));
        assert_eq!(pts[10].actual, Some(2000.0));
        assert_eq!(pts[11].actual, None);
        // Future day: nothing actual yet; non-energy unit: no kWh.
        let before = day[0].1 - Duration::days(1);
        let (_, _, act, rem) = assemble(&slots, None, &day, end, before, Some(0.001));
        assert_eq!((act, rem), (None, Some(24.0)));
        let (_, pred, ..) = assemble(&slots, None, &day, end, now, None);
        assert_eq!(pred, None);
    }

    #[test]
    fn assemble_dst_fold_day() {
        // Sydney 2026-04-05: 03:00 -> 02:00, a 25 h day; 1 kW all day = 25 kWh.
        let tz: Tz = "Australia/Sydney".parse().unwrap();
        let date: NaiveDate = "2026-04-05".parse().unwrap();
        let day = fc::day_slots(tz, date, 60);
        let end = energy::local_midnight(tz, date + Duration::days(1)).with_timezone(&Utc);
        let slots = vec![
            Slot {
                predicted: Some(1000.0),
                ..Slot::default()
            };
            24
        ];
        let (_, pred, ..) = assemble(&slots, None, &day, end, day[0].1, Some(0.001));
        assert_eq!(pred, Some(25.0));
    }
}
