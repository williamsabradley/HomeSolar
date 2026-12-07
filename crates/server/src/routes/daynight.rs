//! Unit 14 (day vs night energy): how much of the house load solar supplied during the day
//! versus the grid shortfall by day and at night. Logic lives in `crate::daynight`; this module
//! reads per-bucket tag averages from a tier and exposes reports, a 24-h profile, a heatmap,
//! CSV and the classification threshold setting.
use axum::{
    extract::{Query, State},
    http::header,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use common::settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;

use super::tags::parse_body;
use super::util::parse_time;
use crate::daynight::{self as dn, Bucket, Period, DEFAULT_PV_THRESHOLD_W};
use crate::tiering::{self, Tier};
use crate::{AppError, AppResult, AppState};

pub const SETTINGS_KEY: &str = "daynight";
/// Ranges up to this span read the 1-minute tier; longer ones read 15-minute buckets.
const FINE_MAX_DAYS: i64 = 35;
/// Profile and heatmap ranges are capped at a year.
const MAX_PROFILE_DAYS: i64 = 366;
/// Report ranges are capped at ~5 years.
const MAX_REPORT_DAYS: i64 = 5 * 366;

/// Tag keys read by this unit.
const PV: &str = "pv_power";
const AC: &str = "ac_power";
const LOAD: &str = "load_power";
const IMPORT: &str = "grid_import_power";
const EXPORT: &str = "grid_export_power";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DayNightSettings {
    /// A bucket is "day" when its average pv_power exceeds this (W).
    #[serde(default = "default_threshold")]
    pub pv_threshold_w: f64,
}

fn default_threshold() -> f64 {
    DEFAULT_PV_THRESHOLD_W
}

impl Default for DayNightSettings {
    fn default() -> Self {
        Self {
            pv_threshold_w: DEFAULT_PV_THRESHOLD_W,
        }
    }
}

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

async fn load_settings(pool: &PgPool) -> AppResult<DayNightSettings> {
    // PUT validates what is stored, so a read error is a real (DB) error, not a fallback case.
    Ok(settings::get::<DayNightSettings>(pool, SETTINGS_KEY)
        .await?
        .unwrap_or_default())
}

async fn get_settings(State(st): State<AppState>) -> AppResult<Json<DayNightSettings>> {
    Ok(Json(load_settings(&st.pool).await?))
}

async fn put_settings(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<DayNightSettings>> {
    let s: DayNightSettings = parse_body(body)?;
    if !s.pv_threshold_w.is_finite() || !(0.0..=100_000.0).contains(&s.pv_threshold_w) {
        return Err(bad("pv_threshold_w must be between 0 and 100000 W"));
    }
    settings::set(&st.pool, SETTINGS_KEY, &s).await?;
    Ok(Json(s))
}

/// Preferred tier by span: 1-minute buckets up to `FINE_MAX_DAYS`, else 15-minute buckets.
pub fn preferred_tier(span: Duration) -> Tier {
    if span <= Duration::days(FINE_MAX_DAYS) {
        Tier::M1
    } else {
        Tier::M15
    }
}

/// Pick the tier to read: the preferred one if it covers the range (back to `from`, or to the
/// oldest data any candidate tier has), else the next coarser one that does (15m, then 1h).
/// `oldest` holds the oldest bucket (epoch ms) of 1m, 15m and 1h.
pub fn choose_tier(preferred: Tier, from_ms: i64, oldest: &[(Tier, Option<i64>)]) -> Tier {
    let earliest = oldest.iter().filter_map(|o| o.1).min();
    let Some(earliest) = earliest else {
        return preferred;
    };
    let target = from_ms.max(earliest);
    oldest
        .iter()
        .filter(|(t, _)| *t >= preferred)
        .find(|(t, o)| o.is_some_and(|o| o <= target + t.bucket_s() * 1000))
        .map(|o| o.0)
        .unwrap_or(preferred)
}

struct Data {
    tier: Tier,
    buckets: Vec<Bucket>,
}

/// Read per-bucket averages of the five power tags over `[from, to)`.
async fn fetch(pool: &PgPool, from: DateTime<Utc>, to: DateTime<Utc>) -> AppResult<Data> {
    let mut oldest = Vec::new();
    for t in [Tier::M1, Tier::M15, Tier::H1] {
        oldest.push((t, tiering::oldest(pool, t).await?));
    }
    let tier = choose_tier(preferred_tier(to - from), from.timestamp_millis(), &oldest);
    let keys = [PV, AC, LOAD, IMPORT, EXPORT];
    let found: Vec<(String, i32)> = sqlx::query_as("SELECT key, id FROM tags WHERE key = ANY($1)")
        .bind(keys.map(String::from).to_vec())
        .fetch_all(pool)
        .await?;
    let id = |k: &str| found.iter().find(|f| f.0 == k).map_or(-1, |f| f.1);
    let ids: Vec<i32> = keys.iter().map(|k| id(k)).collect();
    let (table, col) = tier.table();
    let sql = format!(
        "SELECT {col},
            max(avg) FILTER (WHERE tag_id = $1), max(avg) FILTER (WHERE tag_id = $2),
            max(avg) FILTER (WHERE tag_id = $3), max(avg) FILTER (WHERE tag_id = $4),
            max(avg) FILTER (WHERE tag_id = $5)
         FROM {table} WHERE tag_id = ANY($6) AND {col} >= $7 AND {col} < $8
         GROUP BY 1 ORDER BY 1"
    );
    type R = (
        DateTime<Utc>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
        Option<f64>,
    );
    let rows: Vec<R> = sqlx::query_as(&sql)
        .bind(ids[0])
        .bind(ids[1])
        .bind(ids[2])
        .bind(ids[3])
        .bind(ids[4])
        .bind(&ids)
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;
    // The last bucket may still be filling (real-time aggregation): count only elapsed time.
    let end = to.min(Utc::now());
    let width = tier.bucket_s() as f64;
    let buckets = rows
        .into_iter()
        .filter_map(|r| {
            let dur = width.min((end - r.0).num_milliseconds() as f64 / 1000.0);
            (dur > 0.0).then_some(Bucket {
                ts: r.0,
                dur_s: dur,
                pv: r.1,
                ac: r.2,
                load: r.3,
                import: r.4,
                export: r.5,
            })
        })
        .collect();
    Ok(Data { tier, buckets })
}

#[derive(Deserialize)]
pub struct ReportQuery {
    pub period: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Serialize)]
pub struct Report {
    pub period: &'static str,
    pub from: i64,
    pub to: i64,
    pub tz: String,
    pub tier: &'static str,
    pub bucket_s: i64,
    pub pv_threshold_w: f64,
    pub rows: Vec<dn::Row>,
    pub totals: dn::Stats,
}

/// Default range per period: the last 30 days, 12 weeks or 12 months (including the current
/// one), starting at a local period boundary. An explicit `from` is used as is, so the first
/// row then covers only the part of its period inside the range.
fn report_range(
    q: &ReportQuery,
    tz: Tz,
    now: DateTime<Utc>,
) -> AppResult<(Period, DateTime<Utc>, DateTime<Utc>)> {
    let p = match q.period.as_deref() {
        None | Some("") => Period::Day,
        Some(s) => Period::parse(s).ok_or_else(|| bad(format!("unknown period {s:?}")))?,
    };
    let to = match q.to.as_deref() {
        None | Some("") => now,
        Some(s) => parse_time(s, now)?,
    };
    let from = match q.from.as_deref() {
        None | Some("") => {
            let cur = dn::period_date(to.min(now), tz, p);
            let first = match p {
                Period::Day => cur - Duration::days(29),
                Period::Week => cur - Duration::weeks(11),
                Period::Month => (0..11).fold(cur, |d, _| {
                    // previous month's first day
                    dn::period_date(dn::local_midnight(tz, d) - Duration::days(1), tz, p)
                }),
            };
            dn::local_midnight(tz, first)
        }
        Some(s) => parse_time(s, now)?,
    };
    if to <= from {
        return Err(bad("to must be after from"));
    }
    if to - from > Duration::days(MAX_REPORT_DAYS) {
        return Err(bad("range too long (max 5 years)"));
    }
    Ok((p, from, to))
}

async fn build_report(st: &AppState, q: &ReportQuery) -> AppResult<Report> {
    let tz = st.cfg.timezone;
    let (p, from, to) = report_range(q, tz, Utc::now())?;
    let cfg = load_settings(&st.pool).await?;
    let data = fetch(&st.pool, from, to).await?;
    let (rows, totals) = dn::group(&data.buckets, tz, p, cfg.pv_threshold_w);
    Ok(Report {
        period: p.name(),
        from: from.timestamp_millis(),
        to: to.timestamp_millis(),
        tz: tz.name().to_string(),
        tier: data.tier.name(),
        bucket_s: data.tier.bucket_s(),
        pv_threshold_w: cfg.pv_threshold_w,
        rows,
        totals,
    })
}

async fn report(
    State(st): State<AppState>,
    Query(q): Query<ReportQuery>,
) -> AppResult<Json<Report>> {
    Ok(Json(build_report(&st, &q).await?))
}

fn opt(v: Option<f64>) -> String {
    v.map(|x| x.to_string()).unwrap_or_default()
}

/// CSV of report rows plus a `total` line.
pub fn to_csv(r: &Report) -> String {
    let mut out = String::from(
        "period,start,day_load_kwh,night_load_kwh,total_load_kwh,solar_to_home_kwh,\
         day_shortfall_kwh,night_shortfall_kwh,export_kwh,night_covered_by_export_pct,\
         solar_fraction_pct,day_hours,night_hours,avg_night_w,peak_night_w,base_load_w\n",
    );
    let line = |out: &mut String, label: &str, start: &str, s: &dn::Stats| {
        out.push_str(&format!(
            "{label},{start},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            s.day_load,
            s.night_load,
            s.total_load,
            s.solar_to_home,
            s.day_shortfall,
            s.night_shortfall,
            s.export,
            opt(s.night_covered_by_export_pct),
            opt(s.solar_fraction_pct),
            s.day_hours,
            s.night_hours,
            opt(s.avg_night_w),
            opt(s.peak_night_w),
            opt(s.base_load_w),
        ));
    };
    for row in &r.rows {
        let start = DateTime::from_timestamp_millis(row.start)
            .map(|d| d.to_rfc3339())
            .unwrap_or_default();
        line(&mut out, &row.label, &start, &row.stats);
    }
    if !r.rows.is_empty() {
        line(&mut out, "total", "", &r.totals);
    }
    out
}

async fn csv(
    State(st): State<AppState>,
    Query(q): Query<ReportQuery>,
) -> AppResult<impl IntoResponse> {
    let r = build_report(&st, &q).await?;
    let body = to_csv(&r);
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"daynight-{}.csv\"", r.period),
            ),
        ],
        body,
    ))
}

#[derive(Deserialize)]
pub struct RangeQuery {
    pub from: Option<String>,
    pub to: Option<String>,
    /// Profile slot width in minutes: 15 | 30 | 60 (default 30).
    pub bucket: Option<String>,
}

/// Default: the last 30 local days (including today).
fn range(q: &RangeQuery, tz: Tz, now: DateTime<Utc>) -> AppResult<(DateTime<Utc>, DateTime<Utc>)> {
    let to = match q.to.as_deref() {
        None | Some("") => now,
        Some(s) => parse_time(s, now)?,
    };
    let from = match q.from.as_deref() {
        None | Some("") => dn::local_midnight(
            tz,
            dn::period_date(to.min(now), tz, Period::Day) - Duration::days(29),
        ),
        Some(s) => parse_time(s, now)?,
    };
    if to <= from {
        return Err(bad("to must be after from"));
    }
    if to - from > Duration::days(MAX_PROFILE_DAYS) {
        return Err(bad("range too long (max 366 days)"));
    }
    Ok((from, to))
}

#[derive(Serialize)]
pub struct ProfileResponse {
    pub from: i64,
    pub to: i64,
    pub tz: String,
    pub tier: &'static str,
    /// Slot width actually used (minutes; at least the tier's bucket).
    pub bucket: u32,
    pub pv_threshold_w: f64,
    /// Number of local dates with data.
    pub days: usize,
    pub slots: Vec<dn::ProfileSlot>,
}

async fn profile(
    State(st): State<AppState>,
    Query(q): Query<RangeQuery>,
) -> AppResult<Json<ProfileResponse>> {
    let tz = st.cfg.timezone;
    let slot: u32 = match q.bucket.as_deref() {
        None | Some("") => 30,
        Some("15") => 15,
        Some("30") => 30,
        Some("60") => 60,
        Some(s) => return Err(bad(format!("bucket must be 15, 30 or 60 (got {s:?})"))),
    };
    let (from, to) = range(&q, tz, Utc::now())?;
    let cfg = load_settings(&st.pool).await?;
    let data = fetch(&st.pool, from, to).await?;
    let slot = slot.max((data.tier.bucket_s() / 60) as u32);
    let mut dates: Vec<_> = data
        .buckets
        .iter()
        .map(|b| dn::period_date(b.ts, tz, Period::Day))
        .collect();
    dates.dedup();
    Ok(Json(ProfileResponse {
        from: from.timestamp_millis(),
        to: to.timestamp_millis(),
        tz: tz.name().to_string(),
        tier: data.tier.name(),
        bucket: slot,
        pv_threshold_w: cfg.pv_threshold_w,
        days: dates.len(),
        slots: dn::profile(&data.buckets, tz, slot, cfg.pv_threshold_w),
    }))
}

#[derive(Serialize)]
pub struct HeatmapResponse {
    pub from: i64,
    pub to: i64,
    pub tz: String,
    pub tier: &'static str,
    pub pv_threshold_w: f64,
    #[serde(flatten)]
    pub heatmap: dn::Heatmap,
}

async fn heatmap(
    State(st): State<AppState>,
    Query(q): Query<RangeQuery>,
) -> AppResult<Json<HeatmapResponse>> {
    let tz = st.cfg.timezone;
    let (from, to) = range(&q, tz, Utc::now())?;
    let cfg = load_settings(&st.pool).await?;
    let data = fetch(&st.pool, from, to).await?;
    Ok(Json(HeatmapResponse {
        from: from.timestamp_millis(),
        to: to.timestamp_millis(),
        tz: tz.name().to_string(),
        tier: data.tier.name(),
        pv_threshold_w: cfg.pv_threshold_w,
        heatmap: dn::heatmap(&data.buckets, tz, cfg.pv_threshold_w),
    }))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/daynight", get(report))
        .route("/daynight/csv", get(csv))
        .route("/daynight/profile", get(profile))
        .route("/daynight/heatmap", get(heatmap))
        .route("/daynight/settings", get(get_settings).put(put_settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_choice() {
        assert_eq!(preferred_tier(Duration::days(7)), Tier::M1);
        assert_eq!(preferred_tier(Duration::days(35)), Tier::M1);
        assert_eq!(preferred_tier(Duration::days(90)), Tier::M15);
        let day = 86_400_000;
        let from = 100 * day;
        // 1m covers the range.
        let o = [
            (Tier::M1, Some(from - 10)),
            (Tier::M15, Some(from - day)),
            (Tier::H1, Some(from - day)),
        ];
        assert_eq!(choose_tier(Tier::M1, from, &o), Tier::M1);
        // 1m rolled out past `from`: use 15m.
        let o = [
            (Tier::M1, Some(from + 14 * day)),
            (Tier::M15, Some(from - day)),
            (Tier::H1, Some(from - day)),
        ];
        assert_eq!(choose_tier(Tier::M1, from, &o), Tier::M15);
        // Data only starts after `from` (new install): every tier starts at the same time.
        let o = [
            (Tier::M1, Some(from + 20 * day)),
            (Tier::M15, Some(from + 20 * day)),
            (Tier::H1, Some(from + 20 * day)),
        ];
        assert_eq!(choose_tier(Tier::M1, from, &o), Tier::M1);
        // Nothing anywhere.
        let o = [(Tier::M1, None), (Tier::M15, None), (Tier::H1, None)];
        assert_eq!(choose_tier(Tier::M15, from, &o), Tier::M15);
    }

    #[test]
    fn default_ranges() {
        let tz = chrono_tz::Australia::Perth;
        // 2026-12-07 10:00 Perth
        let now = DateTime::parse_from_rfc3339("2026-12-07T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let q = |p: &str| ReportQuery {
            period: Some(p.into()),
            from: None,
            to: None,
        };
        let (_, f, t) = report_range(&q("day"), tz, now).unwrap();
        assert_eq!(t, now);
        assert_eq!(f.to_rfc3339(), "2026-11-07T16:00:00+00:00");
        let (_, f, _) = report_range(&q("week"), tz, now).unwrap();
        assert_eq!(f.to_rfc3339(), "2026-09-20T16:00:00+00:00"); // Mon 2026-09-21
        let (_, f, _) = report_range(&q("month"), tz, now).unwrap();
        assert_eq!(f.to_rfc3339(), "2025-12-31T16:00:00+00:00");
        assert!(report_range(&q("year"), tz, now).is_err());
        let q2 = ReportQuery {
            period: Some("day".into()),
            from: Some("2026-12-05T12:00:00Z".into()),
            to: None,
        };
        let (_, f, _) = report_range(&q2, tz, now).unwrap();
        assert_eq!(f.to_rfc3339(), "2026-12-05T12:00:00+00:00");
    }
}
