//! Unit 5: energy reports. Per-local-day energy (kWh) from the inverter's counters, rolled up
//! into days, weeks (Monday start), months and years in the configured time zone.
//!
//! Each day's value comes primarily from a lifetime counter (`kind=counter`): the day's maximum
//! minus the previous day's maximum. When the previous day has no data (a gap) or the counter
//! went backwards (a reset), the daily counter's (`kind=daily`) end-of-day maximum is used
//! instead; failing that, the increase since the last earlier reading (gap) or within the day
//! (reset or first data). Without a lifetime counter the daily counter's maximum is used.
//!
//! Data is read from the hourly tier (`samples_1h`, real-time aggregation covers the
//! not-yet-materialized tail down to raw samples), grouped by local day. Where `samples_1h` has
//! been rolled out, `samples_1d` (UTC days, assigned to the local date of their midpoint) is
//! used, which is approximate by the zone's UTC offset.
use std::collections::{BTreeMap, HashMap};

use chrono::{
    DateTime, Datelike, Duration, LocalResult, Months, NaiveDate, NaiveDateTime, TimeZone, Utc,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

/// Report fields that are energies (kWh), in output order.
pub const FIELDS: [&str; 8] = [
    "generation",
    "consumption",
    "import",
    "export",
    "charge",
    "discharge",
    "pv1",
    "pv2",
];
const GEN: usize = 0;
const CONS: usize = 1;
const IMP: usize = 2;
const EXP: usize = 3;

/// Default (lifetime counter, daily counter) tag keys per field.
const DEFAULT_SOURCES: [(&str, &str); 8] = [
    ("gen_total", "gen_today"),
    ("load_total", "load_today"),
    ("import_total", "import_today"),
    ("export_total", "export_today"),
    ("charge_total", "charge_today"),
    ("discharge_total", "discharge_today"),
    ("pv1_energy_total", "pv1_energy_today"),
    ("pv2_energy_total", "pv2_energy_today"),
];

/// Tag whose daily maximum is reported as `peak_power_w`.
pub const PEAK_KEY: &str = "ac_power";

/// Optional settings key overriding the source tags per field, e.g.
/// `{"consumption": {"total": "my_load_integral", "daily": null}}`.
pub const SOURCES_SETTING: &str = "energy_sources";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SourceOverride {
    /// Absent = default tag, `null` = no source, `"key"` = that tag.
    #[serde(default, deserialize_with = "present")]
    pub total: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub daily: Option<Option<String>>,
}

/// Distinguish an explicit `null` (`Some(None)`) from an absent field (`None`, via default).
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
    Year,
}

impl Period {
    pub fn parse(s: &str) -> Option<Period> {
        Some(match s {
            "day" => Period::Day,
            "week" => Period::Week,
            "month" => Period::Month,
            "year" => Period::Year,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Period::Day => "day",
            Period::Week => "week",
            Period::Month => "month",
            Period::Year => "year",
        }
    }

    /// First local date of the period containing `d` (weeks start on Monday).
    pub fn start_of(self, d: NaiveDate) -> NaiveDate {
        match self {
            Period::Day => d,
            Period::Week => d - Duration::days(d.weekday().num_days_from_monday() as i64),
            Period::Month => d.with_day(1).unwrap_or(d),
            Period::Year => NaiveDate::from_ymd_opt(d.year(), 1, 1).unwrap_or(d),
        }
    }

    /// First date of the period after the one starting at `start`.
    pub fn next(self, start: NaiveDate) -> NaiveDate {
        match self {
            Period::Day => start + Duration::days(1),
            Period::Week => start + Duration::days(7),
            Period::Month => start + Months::new(1),
            Period::Year => start + Months::new(12),
        }
    }

    /// Start of the default range ending at `today` (day: 31 days, week: 12 weeks,
    /// month: 12 months; year: caller supplies the first data date).
    pub fn default_from(self, today: NaiveDate) -> NaiveDate {
        match self {
            Period::Day => today - Duration::days(30),
            Period::Week => self.start_of(today) - Duration::days(7 * 11),
            Period::Month => self.start_of(today) - Months::new(11),
            Period::Year => self.start_of(today),
        }
    }
}

/// Local midnight starting `d` (DST gaps at midnight resolve to the first valid instant).
pub fn local_midnight(tz: Tz, d: NaiveDate) -> DateTime<Tz> {
    let ndt: NaiveDateTime = d.and_hms_opt(0, 0, 0).expect("midnight");
    match tz.from_local_datetime(&ndt) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t,
        LocalResult::None => (1..=3)
            .find_map(|h| {
                tz.from_local_datetime(&(ndt + Duration::hours(h)))
                    .earliest()
            })
            .unwrap_or_else(|| tz.from_utc_datetime(&ndt)),
    }
}

/// Aggregated counter readings for one tag on one local day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DayStat {
    /// Maximum reading of the day.
    pub max: f64,
    /// Maximum, but for the first hour of the day only its last reading counts. A daily counter
    /// can still show yesterday's total for a few minutes after midnight (inverter clock skew).
    pub max_adj: f64,
    pub min: f64,
}

impl DayStat {
    fn merge(&mut self, o: DayStat) {
        self.max = self.max.max(o.max);
        self.max_adj = self.max_adj.max(o.max_adj);
        self.min = self.min.min(o.min);
    }
}

pub type Days = BTreeMap<NaiveDate, DayStat>;

/// Energy per day for `dates` (ascending, consecutive) from a lifetime counter's day stats
/// (`total`), the last lifetime reading before the first date (`prior`: its date and value),
/// and a daily counter's day stats (`daily`). See the module docs for the rules.
pub fn daily_energy(
    dates: &[NaiveDate],
    total: Option<&Days>,
    prior: Option<(NaiveDate, f64)>,
    daily: Option<&Days>,
) -> Vec<Option<f64>> {
    let mut last = prior;
    // A day valued from the daily counter alone since `last`: the lifetime increase across
    // the gap would count that day again.
    let mut filled = false;
    dates
        .iter()
        .map(|&d| {
            let daily_v = daily.and_then(|m| m.get(&d)).map(|s| s.max_adj.max(0.0));
            let Some(t) = total.and_then(|m| m.get(&d)) else {
                filled |= daily_v.is_some();
                return daily_v;
            };
            let v = match last {
                // Monotonic since the previous reading (a reading below it means a reset).
                Some((ld, lv)) if t.max >= lv && t.min >= lv - 1e-6 => {
                    if ld + Duration::days(1) == d {
                        Some(t.max - lv)
                    } else if filled {
                        daily_v.or(Some(t.max - t.min))
                    } else {
                        // Gap: the increase also holds the missing days' energy.
                        daily_v.or(Some(t.max - lv))
                    }
                }
                // Reset during the day after passing the previous maximum: only the part
                // before the reset is known without a daily counter.
                Some((_, lv)) if t.max >= lv => daily_v.or(Some(t.max - lv)),
                // Reset (counter went backwards), or the first data ever.
                _ => daily_v.or(Some(t.max - t.min)),
            };
            last = Some((d, t.max));
            filled = false;
            v.map(|x| x.max(0.0))
        })
        .collect()
}

/// Source tag ids per field: (lifetime counter, daily counter).
#[derive(Debug, Clone, Default)]
pub struct Sources {
    pub fields: [(Option<i32>, Option<i32>); 8],
    pub peak: Option<i32>,
}

impl Sources {
    fn ids(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self
            .fields
            .iter()
            .flat_map(|(a, b)| [*a, *b])
            .chain([self.peak])
            .flatten()
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    fn totals(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.fields.iter().filter_map(|f| f.0).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

/// Resolve the source tags (defaults overridden by the `energy_sources` setting).
pub async fn sources(pool: &PgPool) -> anyhow::Result<Sources> {
    let overrides: HashMap<String, SourceOverride> =
        match common::settings::get(pool, SOURCES_SETTING).await {
            Ok(v) => v.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("ignoring malformed {SOURCES_SETTING} setting: {e:#}");
                HashMap::new()
            }
        };
    let tags: Vec<(i32, String)> = sqlx::query_as("SELECT id, key FROM tags")
        .fetch_all(pool)
        .await?;
    let id = |k: Option<&str>| k.and_then(|k| tags.iter().find(|t| t.1 == k).map(|t| t.0));
    let mut s = Sources {
        peak: id(Some(PEAK_KEY)),
        ..Default::default()
    };
    for (i, f) in FIELDS.iter().enumerate() {
        let (dt, dd) = DEFAULT_SOURCES[i];
        let o = overrides.get(*f).cloned().unwrap_or_default();
        let total = o.total.unwrap_or(Some(dt.to_string()));
        let daily = o.daily.unwrap_or(Some(dd.to_string()));
        s.fields[i] = (id(total.as_deref()), id(daily.as_deref()));
    }
    Ok(s)
}

type TagDays = HashMap<i32, Days>;
/// (tag_id, local date, max, max with the first hour's last value, min)
type HourDayRow = (i32, NaiveDate, Option<f64>, Option<f64>, Option<f64>);

fn insert(map: &mut TagDays, tag: i32, d: NaiveDate, s: DayStat) {
    map.entry(tag)
        .or_default()
        .entry(d)
        .and_modify(|x| x.merge(s))
        .or_insert(s);
}

/// Per-tag, per-local-day stats over `[first, last]`.
async fn load_days(
    pool: &PgPool,
    ids: &[i32],
    tz: Tz,
    first: NaiveDate,
    last: NaiveDate,
) -> sqlx::Result<TagDays> {
    let from = local_midnight(tz, first).with_timezone(&Utc);
    let to = local_midnight(tz, last + Duration::days(1)).with_timezone(&Utc);
    let mut out = TagDays::new();
    let rows: Vec<HourDayRow> = sqlx::query_as(
        "SELECT tag_id, (bucket AT TIME ZONE $4)::date AS d, max(max),
                max(CASE WHEN extract(hour FROM bucket AT TIME ZONE $4) = 0 THEN last ELSE max END),
                min(min)
         FROM samples_1h
         WHERE tag_id = ANY($1) AND bucket >= $2 AND bucket < $3
         GROUP BY 1, 2",
    )
    .bind(ids)
    .bind(from)
    .bind(to)
    .bind(tz.name())
    .fetch_all(pool)
    .await?;
    for (tag, d, max, adj, min) in rows {
        if let (Some(max), Some(min)) = (max, min) {
            let adj = adj.unwrap_or(max);
            insert(
                &mut out,
                tag,
                d,
                DayStat {
                    max,
                    max_adj: adj,
                    min,
                },
            );
        }
    }
    // Days the hourly tier no longer holds: fall back to the daily tier (UTC days).
    let h1_oldest: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT min(bucket) FROM samples_1h WHERE tag_id = ANY($1)")
            .bind(ids)
            .fetch_one(pool)
            .await?;
    let cut = h1_oldest.map_or(to, |o| o.min(to));
    if from < cut {
        let rows: Vec<(i32, NaiveDate, Option<f64>, Option<f64>)> = sqlx::query_as(
            "SELECT tag_id, ((bucket + INTERVAL '12 hours') AT TIME ZONE $4)::date, max, min
             FROM samples_1d
             WHERE tag_id = ANY($1) AND bucket >= $2 - INTERVAL '2 days'
               AND bucket + INTERVAL '1 day' <= $3",
        )
        .bind(ids)
        .bind(from)
        .bind(cut)
        .bind(tz.name())
        .fetch_all(pool)
        .await?;
        for (tag, d, max, min) in rows {
            if d < first || d > last {
                continue;
            }
            if let (Some(max), Some(min)) = (max, min) {
                insert(
                    &mut out,
                    tag,
                    d,
                    DayStat {
                        max,
                        max_adj: max,
                        min,
                    },
                );
            }
        }
    }
    Ok(out)
}

/// The last lifetime-counter reading before `first` (its local date and value).
async fn load_prior(
    pool: &PgPool,
    tag: i32,
    tz: Tz,
    first: NaiveDate,
) -> sqlx::Result<Option<(NaiveDate, f64)>> {
    let before = local_midnight(tz, first).with_timezone(&Utc);
    let h: Option<(NaiveDate, f64)> = sqlx::query_as(
        "SELECT (bucket AT TIME ZONE $3)::date, max FROM samples_1h
         WHERE tag_id = $1 AND bucket < $2 AND max IS NOT NULL
         ORDER BY bucket DESC LIMIT 1",
    )
    .bind(tag)
    .bind(before)
    .bind(tz.name())
    .fetch_optional(pool)
    .await?;
    if h.is_some() {
        return Ok(h);
    }
    sqlx::query_as(
        "SELECT ((bucket + INTERVAL '12 hours') AT TIME ZONE $3)::date, max FROM samples_1d
         WHERE tag_id = $1 AND bucket + INTERVAL '1 day' <= $2 AND max IS NOT NULL
         ORDER BY bucket DESC LIMIT 1",
    )
    .bind(tag)
    .bind(before)
    .bind(tz.name())
    .fetch_optional(pool)
    .await
}

/// Energy values of one local day.
#[derive(Debug, Clone, PartialEq)]
pub struct DayValues {
    pub date: NaiveDate,
    pub vals: [Option<f64>; 8],
    pub peak: Option<f64>,
}

/// Compute per-day energy for every date in `[first, last]`.
pub async fn days(
    pool: &PgPool,
    src: &Sources,
    tz: Tz,
    first: NaiveDate,
    last: NaiveDate,
) -> anyhow::Result<Vec<DayValues>> {
    let dates: Vec<NaiveDate> = first.iter_days().take_while(|d| *d <= last).collect();
    let ids = src.ids();
    let data = if ids.is_empty() || dates.is_empty() {
        TagDays::new()
    } else {
        load_days(pool, &ids, tz, first, last).await?
    };
    let mut priors = HashMap::new();
    for t in src.totals() {
        if let Some(p) = load_prior(pool, t, tz, first).await? {
            priors.insert(t, p);
        }
    }
    let mut cols: Vec<Vec<Option<f64>>> = Vec::with_capacity(8);
    for (total, daily) in src.fields {
        cols.push(daily_energy(
            &dates,
            total.and_then(|t| data.get(&t)),
            total.and_then(|t| priors.get(&t).copied()),
            daily.and_then(|t| data.get(&t)),
        ));
    }
    let peak = src.peak.and_then(|t| data.get(&t));
    Ok(dates
        .iter()
        .enumerate()
        .map(|(i, &date)| DayValues {
            date,
            vals: std::array::from_fn(|f| cols[f][i]),
            peak: peak.and_then(|m| m.get(&date)).map(|s| s.max),
        })
        .collect())
}

/// Energy fields of a report row (kWh, %, W). Missing data is null.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Fields {
    pub generation: Option<f64>,
    pub consumption: Option<f64>,
    pub import: Option<f64>,
    pub export: Option<f64>,
    pub charge: Option<f64>,
    pub discharge: Option<f64>,
    pub pv1: Option<f64>,
    pub pv2: Option<f64>,
    /// generation − export
    pub self_consumption_kwh: Option<f64>,
    /// (generation − export) / generation × 100
    pub self_consumption_pct: Option<f64>,
    /// (consumption − import) / consumption × 100
    pub self_sufficiency_pct: Option<f64>,
    pub peak_power_w: Option<f64>,
}

fn round(v: Option<f64>, digits: i32) -> Option<f64> {
    let p = 10f64.powi(digits);
    v.map(|x| (x * p).round() / p)
}

impl Fields {
    /// Build from summed energies, deriving the self-consumption figures.
    pub fn from_sums(vals: [Option<f64>; 8], peak: Option<f64>) -> Fields {
        let (g, c, i, e) = (vals[GEN], vals[CONS], vals[IMP], vals[EXP]);
        let sc = match (g, e) {
            (Some(g), Some(e)) => Some((g - e).max(0.0)),
            _ => None,
        };
        let sc_pct = match (g, sc) {
            (Some(g), Some(sc)) if g > 0.0 => Some((sc / g * 100.0).clamp(0.0, 100.0)),
            _ => None,
        };
        let ss_pct = match (c, i) {
            (Some(c), Some(i)) if c > 0.0 => Some(((c - i) / c * 100.0).clamp(0.0, 100.0)),
            _ => None,
        };
        let r = |k: usize| round(vals[k], 3);
        Fields {
            generation: r(0),
            consumption: r(1),
            import: r(2),
            export: r(3),
            charge: r(4),
            discharge: r(5),
            pv1: r(6),
            pv2: r(7),
            self_consumption_kwh: round(sc, 3),
            self_consumption_pct: round(sc_pct, 1),
            self_sufficiency_pct: round(ss_pct, 1),
            peak_power_w: round(peak, 1),
        }
    }

    /// Sum days (null when no day has data for a field); peak is the maximum.
    pub fn sum(days: &[DayValues]) -> Fields {
        let mut vals = [None; 8];
        let mut peak: Option<f64> = None;
        for d in days {
            for (k, v) in d.vals.iter().enumerate() {
                if let Some(v) = v {
                    vals[k] = Some(vals[k].unwrap_or(0.0) + v);
                }
            }
            if let Some(p) = d.peak {
                peak = Some(peak.map_or(p, |x: f64| x.max(p)));
            }
        }
        Fields::from_sums(vals, peak)
    }
}

/// One report row: a period in local time.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    /// Local date the period starts on (YYYY-MM-DD).
    pub date: NaiveDate,
    /// Period start/end (local midnight, RFC3339 with offset; end exclusive).
    pub start: String,
    pub end: String,
    #[serde(flatten)]
    pub fields: Fields,
}

pub fn row(tz: Tz, start: NaiveDate, end: NaiveDate, days: &[DayValues]) -> Row {
    Row {
        date: start,
        start: local_midnight(tz, start).to_rfc3339(),
        end: local_midnight(tz, end).to_rfc3339(),
        fields: Fields::sum(days),
    }
}

/// Group days into periods starting at `first_start` (a period start) and covering every day.
pub fn rollup(tz: Tz, period: Period, first_start: NaiveDate, days: &[DayValues]) -> Vec<Row> {
    let Some(last) = days.last().map(|d| d.date) else {
        return vec![];
    };
    let mut out = vec![];
    let mut s = first_start;
    while s <= last {
        let e = period.next(s);
        let in_p: Vec<DayValues> = days
            .iter()
            .filter(|d| d.date >= s && d.date < e)
            .cloned()
            .collect();
        out.push(row(tz, s, e, &in_p));
        s = e;
    }
    out
}

/// Earliest local date with data for any energy source (None when there is none).
pub async fn first_date(pool: &PgPool, src: &Sources, tz: Tz) -> sqlx::Result<Option<NaiveDate>> {
    let ids = src.ids();
    if ids.is_empty() {
        return Ok(None);
    }
    let mut best: Option<DateTime<Utc>> = None;
    for view in ["samples_1d", "samples_1h"] {
        let v: Option<DateTime<Utc>> = sqlx::query_scalar(&format!(
            "SELECT min(bucket) FROM {view} WHERE tag_id = ANY($1)"
        ))
        .bind(&ids)
        .fetch_one(pool)
        .await?;
        best = match (best, v) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    Ok(best.map(|b| b.with_timezone(&tz).date_naive()))
}

/// Latest lifetime counter values (tag_latest) as fields.
pub async fn lifetime(pool: &PgPool, src: &Sources) -> sqlx::Result<Fields> {
    let latest: Vec<(i32, f64)> = sqlx::query_as("SELECT tag_id, value FROM tag_latest")
        .fetch_all(pool)
        .await?;
    let vals = std::array::from_fn(|k| {
        src.fields[k]
            .0
            .and_then(|t| latest.iter().find(|x| x.0 == t).map(|x| x.1))
    });
    Ok(Fields::from_sums(vals, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }
    fn st(max: f64, min: f64) -> DayStat {
        DayStat {
            max,
            max_adj: max,
            min,
        }
    }

    #[test]
    fn periods() {
        let w = Period::Week;
        assert_eq!(w.start_of(d("2026-12-06")), d("2026-11-30")); // Sunday -> Monday
        assert_eq!(w.start_of(d("2026-12-07")), d("2026-12-07"));
        assert_eq!(Period::Month.next(d("2026-12-01")), d("2027-01-01"));
        assert_eq!(Period::Year.start_of(d("2026-12-07")), d("2026-01-01"));
        assert_eq!(Period::Month.default_from(d("2026-12-07")), d("2026-01-01"));
        assert_eq!(Period::Week.default_from(d("2026-12-07")), d("2026-09-21"));
        assert_eq!(Period::Day.default_from(d("2026-12-31")), d("2026-12-01"));
    }

    #[test]
    fn midnight_in_zone() {
        let tz: Tz = "Australia/Perth".parse().unwrap();
        let m = local_midnight(tz, d("2026-12-07"));
        assert_eq!(m.to_rfc3339(), "2026-12-07T00:00:00+08:00");
        // America/Havana skips 00:00 -> 01:00 on DST start (2026-03-08).
        let h: Tz = "America/Havana".parse().unwrap();
        let m = local_midnight(h, d("2026-03-08"));
        assert_eq!(m.date_naive(), d("2026-03-08"));
    }

    #[test]
    fn energy_rules() {
        let dates: Vec<_> = [
            "2026-01-01",
            "2026-01-02",
            "2026-01-03",
            "2026-01-04",
            "2026-01-05",
        ]
        .map(d)
        .to_vec();
        let mut total = Days::new();
        total.insert(d("2026-01-01"), st(110.0, 100.0));
        total.insert(d("2026-01-02"), st(125.0, 110.0));
        // 01-03 missing (gap)
        total.insert(d("2026-01-04"), st(140.0, 130.0));
        total.insert(d("2026-01-05"), st(5.0, 0.0)); // reset
        let prior = Some((d("2025-12-31"), 100.0));
        // No daily counter: gap increase goes to the resuming day; reset uses within-day.
        let v = daily_energy(&dates, Some(&total), prior, None);
        assert_eq!(v, vec![Some(10.0), Some(15.0), None, Some(15.0), Some(5.0)]);
        // With a daily counter it is used for the gap day and the reset day.
        let mut daily = Days::new();
        daily.insert(d("2026-01-03"), st(7.0, 0.0));
        daily.insert(d("2026-01-04"), st(8.0, 0.0));
        daily.insert(d("2026-01-05"), st(6.0, 0.0));
        let v = daily_energy(&dates, Some(&total), prior, Some(&daily));
        assert_eq!(
            v,
            vec![Some(10.0), Some(15.0), Some(7.0), Some(8.0), Some(6.0)]
        );
        // Only a daily counter.
        let v = daily_energy(&dates, None, None, Some(&daily));
        assert_eq!(v, vec![None, None, Some(7.0), Some(8.0), Some(6.0)]);
        // A day filled from the daily counter is not counted again by the next lifetime delta.
        let mut daily2 = Days::new();
        daily2.insert(d("2026-01-03"), st(7.0, 0.0));
        let v = daily_energy(&dates[..4], Some(&total), prior, Some(&daily2));
        assert_eq!(v, vec![Some(10.0), Some(15.0), Some(7.0), Some(10.0)]);
        // A mid-day reset after passing the previous maximum is detected (min below it).
        let mut t2 = Days::new();
        t2.insert(d("2026-01-01"), st(105.0, 0.0));
        let v = daily_energy(&dates[..1], Some(&t2), prior, Some(&daily));
        assert_eq!(v, vec![Some(5.0)]);
        let mut daily3 = Days::new();
        daily3.insert(d("2026-01-01"), st(17.0, 0.0));
        let v = daily_energy(&dates[..1], Some(&t2), prior, Some(&daily3));
        assert_eq!(v, vec![Some(17.0)]);
        // First data ever: within-day increase.
        let v = daily_energy(&dates[..1], Some(&total), None, None);
        assert_eq!(v, vec![Some(10.0)]);
    }

    #[test]
    fn source_overrides() {
        let o: SourceOverride = serde_json::from_str(r#"{"total":"x","daily":null}"#).unwrap();
        assert_eq!(o.total, Some(Some("x".into())));
        assert_eq!(o.daily, Some(None));
        let o: SourceOverride = serde_json::from_str("{}").unwrap();
        assert_eq!(o.total, None);
    }

    #[test]
    fn derived_fields() {
        let mut vals = [None; 8];
        vals[GEN] = Some(20.0);
        vals[CONS] = Some(15.0);
        vals[IMP] = Some(5.0);
        vals[EXP] = Some(10.0);
        let f = Fields::from_sums(vals, Some(4000.0));
        assert_eq!(f.self_consumption_kwh, Some(10.0));
        assert_eq!(f.self_consumption_pct, Some(50.0));
        assert_eq!(f.self_sufficiency_pct, Some(66.7));
        assert_eq!(f.charge, None);
        let f = Fields::from_sums([None; 8], None);
        assert_eq!(f.self_sufficiency_pct, None);
    }

    #[test]
    fn rollup_weeks() {
        let tz: Tz = "UTC".parse().unwrap();
        let days: Vec<DayValues> = d("2026-11-30")
            .iter_days()
            .take(10)
            .map(|date| DayValues {
                date,
                vals: [Some(1.0), None, None, None, None, None, None, None],
                peak: Some(date.day() as f64),
            })
            .collect();
        let rows = rollup(tz, Period::Week, d("2026-11-30"), &days);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].fields.generation, Some(7.0));
        assert_eq!(rows[1].fields.generation, Some(3.0));
        assert_eq!(rows[1].end, "2026-12-14T00:00:00+00:00");
        assert_eq!(rows[0].fields.peak_power_w, Some(30.0));
    }
}
