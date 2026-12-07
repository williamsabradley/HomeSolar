//! Unit 5 (energy reports): per-period kWh from the inverter's energy counters.
//! The computation lives in `crate::energy`.
use axum::{
    extract::{Query, State},
    http::header,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use chrono::{Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use super::util::parse_time;
use crate::energy::{self, DayValues, Fields, Period, Row};
use crate::{AppError, AppResult, AppState};

/// Longest accepted range, in days (about 50 years).
const MAX_DAYS: i64 = 366 * 50;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/energy", get(get_energy))
        .route("/energy/csv", get(get_csv))
        .route("/energy/summary", get(get_summary))
}

#[derive(Deserialize, Default)]
pub struct EnergyQuery {
    pub period: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub tz: Option<String>,
}

#[derive(Serialize)]
pub struct EnergyReport {
    pub period: &'static str,
    pub tz: String,
    pub rows: Vec<Row>,
    pub totals: Row,
}

async fn zone(st: &AppState, tz: Option<&str>) -> AppResult<Tz> {
    let Some(s) = tz.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(st.cfg.timezone);
    };
    let bad = || AppError::BadRequest(format!("unknown time zone {s:?}"));
    let tz: Tz = s.parse().map_err(|_| bad())?;
    // The name is also used in SQL (`AT TIME ZONE`): the database must know it too.
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)")
            .bind(tz.name())
            .fetch_one(&st.pool)
            .await?;
    if !known {
        return Err(bad());
    }
    Ok(tz)
}

/// A local date (`YYYY-MM-DD`) or any time `parse_time` accepts. `end` times are exclusive,
/// so `to=<local midnight>` does not include the day that starts there.
fn parse_date(s: &str, tz: Tz, end: bool) -> AppResult<NaiveDate> {
    if let Ok(d) = s.trim().parse::<NaiveDate>() {
        return Ok(d);
    }
    let mut t = parse_time(s, Utc::now())?;
    if end {
        t -= Duration::milliseconds(1);
    }
    Ok(t.with_timezone(&tz).date_naive())
}

async fn build(st: &AppState, q: &EnergyQuery) -> AppResult<EnergyReport> {
    let tz = zone(st, q.tz.as_deref()).await?;
    let period = match q.period.as_deref().map(str::trim) {
        None | Some("") => Period::Day,
        Some(p) => Period::parse(p).ok_or_else(|| {
            AppError::BadRequest(format!("period must be day|week|month|year, not {p:?}"))
        })?,
    };
    let src = energy::sources(&st.pool).await?;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let to = match q.to.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => parse_date(s, tz, true)?,
        None => today,
    }
    .min(today);
    let from = match q.from.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => parse_date(s, tz, false)?,
        None if period == Period::Year => energy::first_date(&st.pool, &src, tz)
            .await?
            .unwrap_or(to)
            .min(to),
        None => period.default_from(to),
    };
    if from > to {
        return Err(AppError::BadRequest("from is after to".into()));
    }
    // Rows cover whole periods (up to today).
    let first = period.start_of(from);
    let end = period.next(period.start_of(to));
    let to = (end - Duration::days(1)).min(today);
    if (to - first).num_days() > MAX_DAYS {
        return Err(AppError::BadRequest("range too long".into()));
    }
    let days = energy::days(&st.pool, &src, tz, first, to).await?;
    let rows = energy::rollup(tz, period, first, &days);
    Ok(EnergyReport {
        period: period.name(),
        tz: tz.name().to_string(),
        totals: energy::row(tz, first, end, &days),
        rows,
    })
}

async fn get_energy(
    State(st): State<AppState>,
    Query(q): Query<EnergyQuery>,
) -> AppResult<Json<EnergyReport>> {
    Ok(Json(build(&st, &q).await?))
}

const CSV_COLUMNS: [&str; 15] = [
    "date",
    "start",
    "end",
    "generation_kwh",
    "consumption_kwh",
    "import_kwh",
    "export_kwh",
    "charge_kwh",
    "discharge_kwh",
    "pv1_kwh",
    "pv2_kwh",
    "self_consumption_kwh",
    "self_consumption_pct",
    "self_sufficiency_pct",
    "peak_power_w",
];

fn csv_line(label: &str, r: &Row) -> String {
    let f = &r.fields;
    let num = |v: Option<f64>| v.map(|x| x.to_string()).unwrap_or_default();
    let mut cols = vec![label.to_string(), r.start.clone(), r.end.clone()];
    cols.extend(
        [
            f.generation,
            f.consumption,
            f.import,
            f.export,
            f.charge,
            f.discharge,
            f.pv1,
            f.pv2,
            f.self_consumption_kwh,
            f.self_consumption_pct,
            f.self_sufficiency_pct,
            f.peak_power_w,
        ]
        .map(num),
    );
    cols.join(",")
}

/// Render a report as CSV: a header, one line per period and a final `total` line.
pub fn to_csv(rep: &EnergyReport) -> String {
    let mut out = CSV_COLUMNS.join(",");
    out.push('\n');
    for r in &rep.rows {
        out.push_str(&csv_line(&r.date.to_string(), r));
        out.push('\n');
    }
    out.push_str(&csv_line("total", &rep.totals));
    out.push('\n');
    out
}

async fn get_csv(
    State(st): State<AppState>,
    Query(q): Query<EnergyQuery>,
) -> AppResult<impl IntoResponse> {
    let rep = build(&st, &q).await?;
    let first = rep
        .rows
        .first()
        .map(|r| r.date.to_string())
        .unwrap_or_default();
    let last = rep
        .rows
        .last()
        .map(|r| r.date.to_string())
        .unwrap_or_default();
    let name = format!("energy-{}-{first}-{last}.csv", rep.period);
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        to_csv(&rep),
    ))
}

#[derive(Serialize)]
pub struct Summary {
    pub tz: String,
    pub today: Row,
    pub yesterday: Row,
    pub week: Row,
    pub month: Row,
    pub year: Row,
    /// Latest lifetime counter readings.
    pub lifetime: Fields,
}

async fn get_summary(
    State(st): State<AppState>,
    Query(q): Query<EnergyQuery>,
) -> AppResult<Json<Summary>> {
    let tz = zone(&st, q.tz.as_deref()).await?;
    let src = energy::sources(&st.pool).await?;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let yesterday = today - Duration::days(1);
    let starts = [
        Period::Week.start_of(today),
        Period::Month.start_of(today),
        Period::Year.start_of(today),
    ];
    let first = starts.into_iter().fold(yesterday, NaiveDate::min);
    let days = energy::days(&st.pool, &src, tz, first, today).await?;
    let span = |s: NaiveDate, e: NaiveDate| {
        let d: Vec<DayValues> = days
            .iter()
            .filter(|d| d.date >= s && d.date < e)
            .cloned()
            .collect();
        energy::row(tz, s, e, &d)
    };
    let period_row = |p: Period| {
        let s = p.start_of(today);
        span(s, p.next(s))
    };
    Ok(Json(Summary {
        tz: tz.name().to_string(),
        today: span(today, today + Duration::days(1)),
        yesterday: span(yesterday, today),
        week: period_row(Period::Week),
        month: period_row(Period::Month),
        year: period_row(Period::Year),
        lifetime: energy::lifetime(&st.pool, &src).await?,
    }))
}
