//! Unit 15 (electricity costs & savings): tariff settings, cost/savings history and a cost
//! forecast. Pricing logic lives in `crate::costs`; this module reads power buckets from the
//! tiers and turns them into priced intervals.
//!
//! Data source per time range (all mean W × bucket hours):
//! - from local midnight yesterday onwards: `samples_1m` (exact for any HH:MM tariff boundary,
//!   and real-time aggregated so today is current),
//! - the 35 days before that: `samples_15m`,
//! - older: `samples_1h` (rate boundaries are then applied per hour).
//!
//! If a finer tier has been rolled out further back than that, the next coarser tier is used.
//! The bucket in progress is weighted by the time elapsed. Limitation: in half-hour-offset zones
//! hourly buckets straddle local midnight (they are attributed to the day they start in).
use std::collections::BTreeMap;

use axum::{
    extract::{Query, State},
    http::header,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;

use super::tags::parse_body;
use super::util::parse_time;
use crate::costs::{
    self, Amounts, DayProfile, Insight, Interval, Period, Powers, Preset, Tariff, Totals,
};
use crate::tiering::{self, Tier};
use crate::{AppError, AppResult, AppState};

const KEYS: [&str; 4] = [
    "grid_import_power",
    "grid_export_power",
    "load_power",
    "ac_power",
];
/// A history day is used for forecasting when at least this many of its 96 slots have data.
const MIN_SLOTS: usize = 48;

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

/// The saved tariff, or the default (A1 + DEBS) when none is saved or it no longer parses.
pub async fn load_tariff(pool: &PgPool) -> AppResult<Tariff> {
    let v: Option<Value> = common::settings::get(pool, costs::SETTINGS_KEY).await?;
    Ok(match v.map(serde_json::from_value::<Tariff>) {
        Some(Ok(t)) => t,
        Some(Err(e)) => {
            tracing::warn!("stored tariff does not parse ({e}); using the default");
            costs::default_tariff()
        }
        None => costs::default_tariff(),
    })
}

async fn get_tariff(State(st): State<AppState>) -> AppResult<Json<Tariff>> {
    Ok(Json(load_tariff(&st.pool).await?))
}

async fn put_tariff(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<Tariff>> {
    let mut t: Tariff = parse_body(body)?;
    t.validate().map_err(bad)?;
    common::settings::set(&st.pool, costs::SETTINGS_KEY, &t).await?;
    Ok(Json(t))
}

async fn get_presets() -> Json<Vec<Preset>> {
    Json(costs::presets())
}

/// UTC instant of local midnight starting `d` (DST gaps: the first valid instant after).
pub fn local_midnight(tz: Tz, d: NaiveDate) -> DateTime<Utc> {
    let t = d.and_time(NaiveTime::MIN);
    (0..4)
        .find_map(|h| tz.from_local_datetime(&(t + Duration::hours(h))).earliest())
        .map(|x| x.with_timezone(&Utc))
        .unwrap_or_else(|| Utc.from_utc_datetime(&t))
}

fn floor_to(t: DateTime<Utc>, secs: i64) -> DateTime<Utc> {
    let s = t.timestamp();
    DateTime::from_timestamp(s - s.rem_euclid(secs), 0).unwrap_or(t)
}

/// First bucket boundary at or after `t` (the first whole bucket a tier fully covers).
fn ceil_to(t: DateTime<Utc>, secs: i64) -> DateTime<Utc> {
    let f = floor_to(t, secs);
    if f == t {
        t
    } else {
        f + Duration::seconds(secs)
    }
}

/// Priced-ready intervals for [from, to), read from the tiers described in the module docs.
pub async fn fetch_intervals(
    pool: &PgPool,
    tz: Tz,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> AppResult<Vec<Interval>> {
    if to <= from {
        return Ok(vec![]);
    }
    let ids: Vec<(String, i32)> = sqlx::query_as("SELECT key, id FROM tags WHERE key = ANY($1)")
        .bind(KEYS.map(String::from).to_vec())
        .fetch_all(pool)
        .await?;
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let slot_of = |id: i32| {
        ids.iter()
            .find(|(_, i)| *i == id)
            .and_then(|(k, _)| KEYS.iter().position(|x| x == k))
    };
    let id_list: Vec<i32> = ids.iter().map(|x| x.1).collect();

    let to_dt = |ms: Option<i64>| ms.and_then(DateTime::from_timestamp_millis);
    let yesterday = now.with_timezone(&tz).date_naive() - Duration::days(1);
    let mut cut_1m = local_midnight(tz, yesterday);
    if let Some(o) = to_dt(tiering::oldest(pool, Tier::M1).await?) {
        cut_1m = cut_1m.max(ceil_to(o, 900));
    }
    let mut cut_15m = floor_to(now - Duration::days(35), 3600);
    if let Some(o) = to_dt(tiering::oldest(pool, Tier::M15).await?) {
        cut_15m = cut_15m.max(ceil_to(o, 3600));
    }
    // Keep cuts aligned to the coarser side's bucket width so no bucket is counted twice.
    let cut_1m = floor_to(cut_1m, 900);
    let cut_15m = floor_to(cut_15m.min(cut_1m), 3600);
    let segments = [
        ("samples_1h", 3600i64, from, to.min(cut_15m)),
        ("samples_15m", 900, from.max(cut_15m), to.min(cut_1m)),
        ("samples_1m", 60, from.max(cut_1m), to),
    ];

    let mut out = vec![];
    for (table, width, lo, hi) in segments {
        if hi <= lo {
            continue;
        }
        // Include a bucket that straddles `lo` only if it starts at/after `lo` (buckets are
        // aligned, and range edges are local midnights in whole/half-hour zones).
        let rows: Vec<(DateTime<Utc>, i32, Option<f64>)> = sqlx::query_as(&format!(
            "SELECT bucket, tag_id, avg::float8 FROM {table}
             WHERE tag_id = ANY($1) AND bucket >= $2 AND bucket < $3 ORDER BY bucket"
        ))
        .bind(&id_list)
        .bind(lo)
        .bind(hi)
        .fetch_all(pool)
        .await?;
        let mut by_bucket: BTreeMap<DateTime<Utc>, Powers> = BTreeMap::new();
        for (b, id, v) in rows {
            let p = by_bucket.entry(b).or_default();
            match slot_of(id) {
                Some(0) => p.import_w = v,
                Some(1) => p.export_w = v,
                Some(2) => p.load_w = v,
                Some(3) => p.ac_w = v,
                _ => {}
            }
        }
        out.extend(by_bucket.into_iter().map(|(b, p)| {
            // The bucket still in progress only covers up to now.
            let secs = (now - b).num_seconds().clamp(0, width);
            p.interval(b.with_timezone(&tz).naive_local(), secs as f64 / 3600.0)
        }));
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct CostsQuery {
    pub period: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Serialize)]
pub struct CostRow {
    /// Local period start (RFC3339 with offset).
    pub start: String,
    /// Exclusive local period end.
    pub end: String,
    pub label: String,
    #[serde(flatten)]
    pub amounts: Amounts,
}

#[derive(Serialize)]
pub struct CostsResponse {
    pub period: String,
    pub plan_name: String,
    pub currency: String,
    pub note: String,
    pub rows: Vec<CostRow>,
    pub totals: Amounts,
    pub insight: Insight,
}

async fn oldest_data(pool: &PgPool) -> AppResult<Option<DateTime<Utc>>> {
    let mut best: Option<i64> = None;
    for t in Tier::ALL {
        if let Some(o) = tiering::oldest(pool, t).await? {
            best = Some(best.map_or(o, |b| b.min(o)));
        }
    }
    Ok(best.and_then(DateTime::from_timestamp_millis))
}

async fn compute(st: &AppState, q: &CostsQuery) -> AppResult<CostsResponse> {
    let period_s = q.period.as_deref().unwrap_or("day");
    let period = Period::parse(period_s).ok_or_else(|| {
        bad(format!(
            "period must be day, week, month or year, not {period_s:?}"
        ))
    })?;
    let tz = st.cfg.timezone;
    let now = Utc::now();
    let today = now.with_timezone(&tz).date_naive();
    let from = q.from.as_deref().map(|s| parse_time(s, now)).transpose()?;
    let to = q.to.as_deref().map(|s| parse_time(s, now)).transpose()?;
    if let (Some(f), Some(t)) = (from, to) {
        if t <= f {
            return Err(bad("to must be after from"));
        }
    }
    let oldest = oldest_data(&st.pool)
        .await?
        .map_or(today, |o| o.with_timezone(&tz).date_naive());
    let first = match from {
        Some(f) => f.with_timezone(&tz).date_naive(),
        None => period.default_from(today).unwrap_or(oldest),
    };
    // Rows never start before the oldest data (keeps explicit ranges bounded).
    let first = period.start(first.max(period.start(oldest)));
    let last = match to {
        Some(t) => (t - Duration::milliseconds(1))
            .with_timezone(&tz)
            .date_naive(),
        None => today,
    }
    .min(today);
    let tariff = load_tariff(&st.pool).await?;
    let lo = local_midnight(tz, first);
    let hi = local_midnight(tz, period.next(period.start(last))).min(now);
    let ivs = fetch_intervals(&st.pool, tz, lo, hi, now).await?;
    let days = costs::price_days(&tariff, &ivs);
    let mut totals = Totals::default();
    let rows = if last < first {
        vec![]
    } else {
        costs::roll_up(&days, period, first, last)
    };
    let fmt = |d: NaiveDate| local_midnight(tz, d).with_timezone(&tz).to_rfc3339();
    let rows = rows
        .into_iter()
        .map(|(s, t)| {
            totals.add(&t);
            CostRow {
                start: fmt(s),
                end: fmt(period.next(s)),
                label: period.label(s),
                amounts: t.row(),
            }
        })
        .collect();
    Ok(CostsResponse {
        period: period.name().into(),
        plan_name: tariff.plan_name.clone(),
        currency: tariff.currency.clone(),
        note: tariff.note.clone(),
        rows,
        totals: totals.row(),
        insight: costs::insight(&tariff, &totals),
    })
}

async fn get_costs(
    State(st): State<AppState>,
    Query(q): Query<CostsQuery>,
) -> AppResult<Json<CostsResponse>> {
    Ok(Json(compute(&st, &q).await?))
}

const CSV_COLUMNS: &str = "start,label,days,import_kwh,export_kwh,load_kwh,solar_to_home_kwh,export_peak_kwh,export_offpeak_kwh,import_cost,supply_cost,export_credit,net_cost,without_solar_cost,savings,avoided_import";

async fn get_csv(State(st): State<AppState>, Query(q): Query<CostsQuery>) -> AppResult<Response> {
    let r = compute(&st, &q).await?;
    let mut out = String::from(CSV_COLUMNS);
    out.push('\n');
    let line = |start: &str, label: &str, a: &Amounts| {
        format!(
            "{start},{label},{},{},{},{},{},{},{},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2},{:.2}\n",
            a.days,
            a.import_kwh,
            a.export_kwh,
            a.load_kwh,
            a.solar_to_home_kwh,
            a.export_peak_kwh,
            a.export_offpeak_kwh,
            a.import_cost,
            a.supply_cost,
            a.export_credit,
            a.net_cost,
            a.without_solar_cost,
            a.savings,
            a.avoided_import
        )
    };
    for row in &r.rows {
        out.push_str(&line(&row.start, &row.label, &row.amounts));
    }
    out.push_str(&line("", "total", &r.totals));
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"costs-{}.csv\"", r.period),
            ),
        ],
        out,
    )
        .into_response())
}

// ---------------------------------------------------------------------------------------------
// Forecast

#[derive(Deserialize)]
pub struct ForecastQuery {
    pub method: Option<String>,
    pub days: Option<i64>,
}

#[derive(Serialize)]
pub struct Band {
    pub net_cost_low: f64,
    pub net_cost_high: f64,
    pub savings_low: f64,
    pub savings_high: f64,
}

#[derive(Serialize)]
pub struct DayForecast {
    pub date: String,
    #[serde(flatten)]
    pub amounts: Amounts,
    pub band: Option<Band>,
}

#[derive(Serialize)]
pub struct TodayForecast {
    pub date: String,
    /// Priced actual data since local midnight (includes the full day's supply charge).
    pub actual: Amounts,
    /// Actual so far + predicted remainder; null without history.
    pub projected: Option<Amounts>,
    pub band: Option<Band>,
}

#[derive(Serialize)]
pub struct MonthForecast {
    pub month: String,
    #[serde(flatten)]
    pub amounts: Amounts,
    /// Days priced from measured data (before today).
    pub days_actual: u32,
    /// Days filled in with the prediction (today counts as predicted).
    pub days_predicted: u32,
}

#[derive(Serialize)]
pub struct Components {
    pub yesterday: usize,
    pub week: usize,
    pub month: usize,
}

#[derive(Serialize)]
pub struct ForecastResponse {
    pub method: String,
    pub plan_name: String,
    pub note: String,
    /// History days whose profiles feed the prediction and the band.
    pub days_used: usize,
    pub components: Components,
    pub today: TodayForecast,
    pub days: Vec<DayForecast>,
    pub projected_month: Option<MonthForecast>,
    /// Net cost over the next 91 days (today included).
    pub projected_quarter_bill: Option<f64>,
    /// Savings over the next 365 days (today included).
    pub projected_annual_savings: Option<f64>,
    /// Based on the last 30 days of measured data.
    pub insight: Insight,
    /// Explanation when there is no usable history.
    pub message: Option<String>,
}

fn price_one(tariff: &Tariff, date: NaiveDate, ivs: &[Interval]) -> Totals {
    costs::price_days(tariff, ivs)
        .remove(&date)
        .unwrap_or(Totals {
            supply_c: tariff.supply_c_per_day,
            days: 1,
            ..Default::default()
        })
}

fn make_band(tots: &[Totals]) -> Option<Band> {
    let net: Vec<f64> = tots.iter().map(|t| t.net_c()).collect();
    let sav: Vec<f64> = tots.iter().map(|t| t.savings_c()).collect();
    let (nl, nh) = costs::band(&net)?;
    let (sl, sh) = costs::band(&sav)?;
    Some(Band {
        net_cost_low: costs::dollars(nl),
        net_cost_high: costs::dollars(nh),
        savings_low: costs::dollars(sl),
        savings_high: costs::dollars(sh),
    })
}

async fn forecast(
    State(st): State<AppState>,
    Query(q): Query<ForecastQuery>,
) -> AppResult<Json<ForecastResponse>> {
    let method = q.method.as_deref().unwrap_or("blend");
    if !matches!(method, "yesterday" | "week" | "month" | "blend") {
        return Err(bad(format!(
            "method must be yesterday, week, month or blend, not {method:?}"
        )));
    }
    let n_days = q.days.unwrap_or(7);
    if !(1..=60).contains(&n_days) {
        return Err(bad("days must be 1..60"));
    }
    let tz = st.cfg.timezone;
    let now = Utc::now();
    let now_local = now.with_timezone(&tz).naive_local();
    let today = now_local.date();
    let tariff = load_tariff(&st.pool).await?;
    let ivs = fetch_intervals(
        &st.pool,
        tz,
        local_midnight(tz, today - Duration::days(30)),
        now,
        now,
    )
    .await?;
    Ok(Json(build_forecast(
        &tariff, method, n_days, today, now_local, &ivs,
    )))
}

/// Pure part of the forecast (testable): `ivs` = measured intervals from 30 days ago to now.
pub fn build_forecast(
    tariff: &Tariff,
    method: &str,
    n_days: i64,
    today: NaiveDate,
    now_local: NaiveDateTime,
    ivs: &[Interval],
) -> ForecastResponse {
    let (today_ivs, hist_ivs): (Vec<Interval>, Vec<Interval>) =
        ivs.iter().partition(|i| i.local.date() >= today);
    let mut profiles: BTreeMap<NaiveDate, DayProfile> = BTreeMap::new();
    for iv in &hist_ivs {
        profiles.entry(iv.local.date()).or_default().add(iv);
    }
    let hist_days = costs::price_days(tariff, &hist_ivs);
    let usable = |back_from: i64, back_to: i64| -> Vec<NaiveDate> {
        (back_from..=back_to)
            .rev()
            .map(|k| today - Duration::days(k))
            .filter(|d| profiles.get(d).is_some_and(|p| p.coverage() >= MIN_SLOTS))
            .collect()
    };
    let yday = usable(1, 1);
    let week = usable(1, 7);
    let month = usable(1, 30);
    let mean = |ds: &[NaiveDate]| -> Option<DayProfile> {
        (!ds.is_empty())
            .then(|| costs::mean_profile(&ds.iter().map(|d| &profiles[d]).collect::<Vec<_>>()))
    };
    let (profile, band_days) = match method {
        "yesterday" => (mean(&yday), yday.clone()),
        "week" => (mean(&week), week.clone()),
        "month" => (mean(&month), month.clone()),
        _ => {
            let (w, y, m) = (mean(&week), mean(&yday), mean(&month));
            (
                costs::blend(&[(0.5, w.as_ref()), (0.3, y.as_ref()), (0.2, m.as_ref())]),
                month.clone(),
            )
        }
    };
    let band_profiles: Vec<&DayProfile> = band_days.iter().map(|d| &profiles[d]).collect();

    // Today: actual so far + the rest of the day from the profile.
    let slot = costs::slot_of(now_local);
    let into_slot = (now_local.minute() % 15) as f64 * 60.0 + now_local.second() as f64;
    let frac = (1.0 - into_slot / 900.0).clamp(0.0, 1.0);
    let actual = price_one(tariff, today, &today_ivs);
    let today_with = |p: &DayProfile| {
        let mut all = today_ivs.clone();
        all.extend(p.intervals(today, slot, frac, Some(now_local)));
        price_one(tariff, today, &all)
    };
    let predict =
        |d: NaiveDate, p: &DayProfile| price_one(tariff, d, &p.intervals(d, 0, 1.0, None));

    let mut insight_totals = Totals::default();
    for t in hist_days.values() {
        insight_totals.add(t);
    }
    insight_totals.add(&actual);
    let insight = costs::insight(tariff, &insight_totals);
    let components = Components {
        yesterday: yday.len(),
        week: week.len(),
        month: month.len(),
    };

    let Some(profile) = profile else {
        return ForecastResponse {
            method: method.into(),
            plan_name: tariff.plan_name.clone(),
            note: tariff.note.clone(),
            days_used: 0,
            components,
            today: TodayForecast {
                date: today.to_string(),
                actual: actual.row(),
                projected: None,
                band: None,
            },
            days: vec![],
            projected_month: None,
            projected_quarter_bill: None,
            projected_annual_savings: None,
            insight,
            message: Some(format!(
                "No complete day of history for the '{method}' method yet: a forecast needs at least one past day with data ({MIN_SLOTS} of 96 quarter-hours)."
            )),
        };
    };

    let projected_today = today_with(&profile);
    let today_band = make_band(
        &band_profiles
            .iter()
            .map(|p| today_with(p))
            .collect::<Vec<_>>(),
    );
    let days = (1..=n_days)
        .map(|i| {
            let d = today + Duration::days(i);
            let band = make_band(
                &band_profiles
                    .iter()
                    .map(|p| predict(d, p))
                    .collect::<Vec<_>>(),
            );
            DayForecast {
                date: d.to_string(),
                amounts: predict(d, &profile).row(),
                band,
            }
        })
        .collect();

    // This month: measured days before today, predictions for missing days, today and the rest.
    let m_start = Period::Month.start(today);
    let m_end = Period::Month.next(m_start);
    let mut month_t = projected_today;
    let (mut days_actual, mut days_predicted) = (0, 1);
    let mut d = m_start;
    while d < m_end {
        if d != today {
            let measured = d < today && profiles.get(&d).is_some_and(|p| p.coverage() >= MIN_SLOTS);
            match hist_days.get(&d).filter(|_| measured) {
                Some(t) => {
                    month_t.add(t);
                    days_actual += 1;
                }
                None => {
                    month_t.add(&predict(d, &profile));
                    days_predicted += 1;
                }
            }
        }
        d += Duration::days(1);
    }
    let mut quarter = projected_today.net_c();
    let mut annual = projected_today.savings_c();
    for i in 1..365 {
        let t = predict(today + Duration::days(i), &profile);
        if i < 91 {
            quarter += t.net_c();
        }
        annual += t.savings_c();
    }

    ForecastResponse {
        method: method.into(),
        plan_name: tariff.plan_name.clone(),
        note: tariff.note.clone(),
        days_used: band_days.len(),
        components,
        today: TodayForecast {
            date: today.to_string(),
            actual: actual.row(),
            projected: Some(projected_today.row()),
            band: today_band,
        },
        days,
        projected_month: Some(MonthForecast {
            month: m_start.format("%Y-%m").to_string(),
            amounts: month_t.row(),
            days_actual,
            days_predicted,
        }),
        projected_quarter_bill: Some(costs::dollars(quarter)),
        projected_annual_savings: Some(costs::dollars(annual)),
        insight,
        message: None,
    }
}

// ---------------------------------------------------------------------------------------------
// Plan comparison: the same measured history priced under each Synergy preset and the saved tariff.

#[derive(Deserialize)]
pub struct CompareQuery {
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Serialize)]
pub struct PlanResult {
    /// Preset id, or "current" for the saved tariff.
    pub id: String,
    pub name: String,
    pub current: bool,
    #[serde(flatten)]
    pub amounts: Amounts,
    /// net_cost × 365 / days_used (null without data).
    pub annual_net_cost: Option<f64>,
    pub annual_savings: Option<f64>,
    /// annual_net_cost − the current tariff's (negative = cheaper than current).
    pub annual_diff_vs_current: Option<f64>,
    pub cheapest: bool,
    pub requires_advanced_meter: bool,
}

#[derive(Serialize)]
pub struct CompareResponse {
    pub from: String,
    pub to: String,
    pub days_used: u32,
    /// Fewer than 7 days of data.
    pub low_confidence: bool,
    pub note: String,
    pub plans: Vec<PlanResult>,
}

/// The preset plans compared (all with DEBS exports).
pub fn compare_plans() -> Vec<(&'static str, Tariff, bool)> {
    vec![
        ("synergy_a1_debs", costs::default_tariff(), false),
        ("synergy_midday_saver", costs::midday_saver(), true),
        ("synergy_ev_add_on", costs::ev_add_on(), true),
    ]
}

/// Price `ivs` under the saved tariff (first) and every comparison plan.
pub fn compare(current: &Tariff, ivs: &[Interval]) -> (u32, Vec<PlanResult>) {
    let mut plans: Vec<(String, Tariff, bool, bool)> =
        vec![("current".into(), current.clone(), true, false)];
    plans.extend(
        compare_plans()
            .into_iter()
            .map(|(id, t, adv)| (id.to_string(), t, false, adv)),
    );
    let priced: Vec<Totals> = plans
        .iter()
        .map(|(_, t, _, _)| {
            let mut tot = Totals::default();
            for d in costs::price_days(t, ivs).values() {
                tot.add(d);
            }
            tot
        })
        .collect();
    let days = priced[0].days;
    let annual = |c: f64| (days > 0).then(|| costs::dollars(c * 365.0 / days as f64));
    let cur_annual = annual(priced[0].net_c());
    let min_net = priced
        .iter()
        .map(|t| t.net_c())
        .fold(f64::INFINITY, f64::min);
    let out = plans
        .into_iter()
        .zip(priced)
        .map(|((id, t, current, adv), tot)| {
            let a = annual(tot.net_c());
            PlanResult {
                id,
                name: t.plan_name,
                current,
                amounts: tot.row(),
                annual_net_cost: a,
                annual_savings: annual(tot.savings_c()),
                annual_diff_vs_current: a
                    .zip(cur_annual)
                    .map(|(a, c)| ((a - c) * 100.0).round() / 100.0),
                cheapest: days > 0 && (tot.net_c() - min_net).abs() < 1e-6,
                requires_advanced_meter: adv,
            }
        })
        .collect();
    (days, out)
}

async fn get_compare(
    State(st): State<AppState>,
    Query(q): Query<CompareQuery>,
) -> AppResult<Json<CompareResponse>> {
    let tz = st.cfg.timezone;
    let now = Utc::now();
    let today = now.with_timezone(&tz).date_naive();
    // Whole local days only (annualising partial days would mix partial energy with full
    // supply charges): from -> start of its day, to -> start of its day (today is excluded).
    let day_of = |t: DateTime<Utc>| t.with_timezone(&tz).date_naive();
    let from_d = match q.from.as_deref() {
        Some(s) => day_of(parse_time(s, now)?),
        None => today - Duration::days(30),
    };
    let to_d = match q.to.as_deref() {
        Some(s) => day_of(parse_time(s, now)?),
        None => today,
    }
    .min(today);
    if to_d <= from_d {
        return Err(bad("the range must cover at least one whole past day"));
    }
    let (from, to) = (local_midnight(tz, from_d), local_midnight(tz, to_d));
    let current = load_tariff(&st.pool).await?;
    let ivs = fetch_intervals(&st.pool, tz, from, to, now).await?;
    let (days_used, plans) = compare(&current, &ivs);
    Ok(Json(CompareResponse {
        from: from.with_timezone(&tz).to_rfc3339(),
        to: to.with_timezone(&tz).to_rfc3339(),
        days_used,
        low_confidence: days_used < 7,
        note: costs::RATES_NOTE.into(),
        plans,
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/costs", get(get_costs))
        .route("/costs/csv", get(get_csv))
        .route("/costs/forecast", get(forecast))
        .route("/costs/tariff", get(get_tariff).put(put_tariff))
        .route("/costs/presets", get(get_presets))
        .route("/costs/compare", get(get_compare))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_day(date: NaiveDate) -> Vec<Interval> {
        (0..96)
            .map(|s| {
                let h = s / 4;
                let sun = (9..17).contains(&h);
                Powers {
                    load_w: Some(1000.0),
                    ac_w: Some(if sun { 3000.0 } else { 0.0 }),
                    import_w: Some(if sun { 0.0 } else { 1000.0 }),
                    export_w: Some(if sun { 2000.0 } else { 0.0 }),
                }
                .interval(
                    date.and_hms_opt(h as u32, (s % 4) as u32 * 15, 0).unwrap(),
                    0.25,
                )
            })
            .collect()
    }

    #[test]
    fn compare_annualises_and_flags_cheapest() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let mut ivs = vec![];
        for k in 1..=2 {
            ivs.extend(flat_day(today - Duration::days(k)));
        }
        let (days, plans) = compare(&costs::default_tariff(), &ivs);
        assert_eq!(days, 2);
        assert_eq!(plans.len(), 4);
        assert!(plans[0].current);
        // Current = A1 + DEBS: 587.40c/day → 2 days 11.75, annual 2144.01.
        assert_eq!(plans[0].amounts.net_cost, 11.75);
        assert_eq!(plans[0].annual_net_cost, Some(2144.01));
        assert_eq!(plans[0].annual_diff_vs_current, Some(0.0));
        // Midday Saver: imports 00–09 (9 kWh × 24.34) + 17–21 (4 × 55.33) + 21–24 (3 × 24.34)
        // = 219.06 + 221.32 + 73.02 = 513.40c; + 132.78 supply − 64 credit = 582.18c/day.
        let ms = &plans[2];
        assert_eq!(ms.id, "synergy_midday_saver");
        assert_eq!(ms.amounts.net_cost, 11.64);
        assert_eq!(ms.annual_net_cost, Some(2124.96));
        assert!(ms.requires_advanced_meter);
        // EV: 23–06 at 19.92: 00–06 (6) + 23–24 (1) = 7 × 19.92 = 139.44; 06–09 (3) and
        // 21–23 (2) at 24.34 = 121.70; peak 221.32 → 482.46c + 132.78 − 64 = 551.24c/day.
        let ev = &plans[3];
        assert_eq!(ev.amounts.net_cost, 11.02);
        assert!(ev.cheapest);
        assert!(!plans[0].cheapest && !plans[1].cheapest && !ms.cheapest);
        assert_eq!(ev.annual_diff_vs_current, Some(-131.98));
        let (days, plans) = compare(&costs::default_tariff(), &[]);
        assert_eq!(days, 0);
        assert!(plans
            .iter()
            .all(|p| p.annual_net_cost.is_none() && !p.cheapest));
    }

    #[test]
    fn forecast_from_identical_days() {
        let t = costs::default_tariff();
        let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let mut ivs = vec![];
        for k in 2..=4 {
            ivs.extend(flat_day(today - Duration::days(k)));
        }
        // Today: midnight to 06:00 measured (all import).
        ivs.extend(flat_day(today).into_iter().take(24));
        let now = today.and_hms_opt(6, 0, 0).unwrap();
        let f = build_forecast(&t, "week", 7, today, now, &ivs);
        assert_eq!(f.days_used, 3);
        assert_eq!(f.components.yesterday, 0);
        assert_eq!(f.days.len(), 7);
        let d = &f.days[0];
        assert_eq!(d.amounts.net_cost, 5.87);
        assert_eq!(d.amounts.savings, 3.30);
        let b = d.band.as_ref().unwrap();
        assert_eq!((b.net_cost_low, b.net_cost_high), (5.87, 5.87));
        let p = f.today.projected.as_ref().unwrap();
        assert_eq!(p.net_cost, 5.87);
        assert_eq!(f.today.actual.import_kwh, 6.0);
        // 91 identical days, 365 days of savings.
        assert_eq!(
            f.projected_quarter_bill,
            Some(5.874 * 91.0_f64).map(|v| (v * 100.0).round() / 100.0)
        );
        assert_eq!(f.projected_annual_savings, Some(1204.79)); // 330.08c × 365
        let m = f.projected_month.as_ref().unwrap();
        assert_eq!(m.days_actual + m.days_predicted, 31);
        assert_eq!(m.days_actual, 3);

        // Blend with yesterday missing redistributes weights; same result here.
        let f = build_forecast(&t, "blend", 3, today, now, &ivs);
        assert_eq!(f.days[2].amounts.net_cost, 5.87);
        // Yesterday method: no data → graceful.
        let f = build_forecast(&t, "yesterday", 3, today, now, &ivs);
        assert!(f.projected_month.is_none());
        assert!(f.message.is_some());
        assert_eq!(f.today.actual.import_kwh, 6.0);
    }
}
