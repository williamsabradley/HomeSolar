//! Unit 14: day vs night energy. Pure classification / integration logic (no DB access).
//!
//! The route (`routes/daynight.rs`) reads per-bucket averages of the power tags from a tier
//! (`samples_1m` or `samples_15m`), turns each into a [`Bucket`], and this module:
//! - derives per-bucket powers ([`derive`]): load, grid import/export and `solar_to_home`
//!   = clamp(ac_power − export, 0, load) (fallback load − import when ac_power is missing);
//! - classifies the bucket as "day" when avg pv_power > the threshold (default 50 W), else "night";
//! - integrates energy as avg W × bucket duration and groups buckets into local calendar
//!   periods ([`Agg`], [`period_start`]), an average 24-h profile ([`Profile`]) and an
//!   hour × date heatmap ([`Heatmap`]).
use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde::Serialize;

pub const DEFAULT_PV_THRESHOLD_W: f64 = 50.0;

/// Average powers (W) of one time bucket; `None` when a tag has no data in the bucket.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bucket {
    pub ts: DateTime<Utc>,
    pub dur_s: f64,
    pub pv: Option<f64>,
    pub ac: Option<f64>,
    pub load: Option<f64>,
    pub import: Option<f64>,
    pub export: Option<f64>,
}

/// Derived per-bucket powers (W).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Derived {
    pub is_day: bool,
    pub load: f64,
    pub import: f64,
    pub export: f64,
    pub solar: f64,
}

fn nn(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite()).map(|x| x.max(0.0))
}

/// Classify and derive one bucket. Returns `None` when the house load cannot be determined
/// (no `load_power` and not enough data to reconstruct it as solar→home + import).
pub fn derive(b: &Bucket, pv_threshold_w: f64) -> Option<Derived> {
    let (pv, ac, imp, exp) = (nn(b.pv), nn(b.ac), nn(b.import), nn(b.export));
    let export = exp.unwrap_or(0.0);
    let load = match nn(b.load) {
        Some(l) => l,
        None => {
            // load = solar used locally + grid import
            let ac = ac?;
            let imp = imp?;
            (ac - export).max(0.0) + imp
        }
    };
    let solar = match ac {
        Some(ac) => (ac - export).min(load).max(0.0),
        None => (load - imp.unwrap_or(load)).max(0.0),
    };
    let import = imp.unwrap_or((load - solar).max(0.0));
    let is_day = pv.or(ac).is_some_and(|p| p > pv_threshold_w);
    Some(Derived {
        is_day,
        load,
        import,
        export,
        solar,
    })
}

/// Calendar period for report rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
}

impl Period {
    pub fn parse(s: &str) -> Option<Period> {
        match s {
            "day" => Some(Period::Day),
            "week" => Some(Period::Week),
            "month" => Some(Period::Month),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Period::Day => "day",
            Period::Week => "week",
            Period::Month => "month",
        }
    }
}

/// UTC instant of local midnight starting `date` (the first valid local time if midnight is
/// skipped by a DST change).
pub fn local_midnight(tz: Tz, date: NaiveDate) -> DateTime<Utc> {
    let mut t = date.and_hms_opt(0, 0, 0).expect("midnight");
    for _ in 0..4 {
        if let Some(d) = tz.from_local_datetime(&t).earliest() {
            return d.with_timezone(&Utc);
        }
        t += Duration::minutes(30);
    }
    Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).expect("midnight"))
}

/// Local calendar date (first day) of the period containing `ts`. Weeks start on Monday.
pub fn period_date(ts: DateTime<Utc>, tz: Tz, p: Period) -> NaiveDate {
    let d = ts.with_timezone(&tz).date_naive();
    match p {
        Period::Day => d,
        Period::Week => d - Duration::days(d.weekday().num_days_from_monday() as i64),
        Period::Month => d.with_day(1).expect("day 1"),
    }
}

/// First day of the period after the one starting on `d`.
pub fn next_period_date(d: NaiveDate, p: Period) -> NaiveDate {
    match p {
        Period::Day => d + Duration::days(1),
        Period::Week => d + Duration::days(7),
        Period::Month => {
            let (y, m) = if d.month() == 12 {
                (d.year() + 1, 1)
            } else {
                (d.year(), d.month() + 1)
            };
            NaiveDate::from_ymd_opt(y, m, 1).expect("first of month")
        }
    }
}

/// UTC start of the local period containing `ts`.
pub fn period_start(ts: DateTime<Utc>, tz: Tz, p: Period) -> DateTime<Utc> {
    local_midnight(tz, period_date(ts, tz, p))
}

/// Label for a period row: `YYYY-MM-DD` (day, week = its Monday) or `YYYY-MM` (month).
pub fn period_label(d: NaiveDate, p: Period) -> String {
    match p {
        Period::Month => d.format("%Y-%m").to_string(),
        _ => d.format("%Y-%m-%d").to_string(),
    }
}

/// Time-weighted percentile (`q` in 0..=1) of `(value, weight)` pairs: the smallest value at
/// which the cumulative weight reaches `q` of the total (so a short partial bucket counts less).
pub fn percentile(values: &[(f64, f64)], q: f64) -> Option<f64> {
    let total: f64 = values.iter().map(|v| v.1.max(0.0)).sum();
    if values.is_empty() || total <= 0.0 {
        return None;
    }
    let mut v: Vec<(f64, f64)> = values.to_vec();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let target = q.clamp(0.0, 1.0) * total;
    let mut cum = 0.0;
    for (x, w) in &v {
        cum += w.max(0.0);
        if cum >= target - 1e-9 * total && cum > 0.0 {
            return Some(*x);
        }
    }
    v.last().map(|x| x.0)
}

const WS_PER_KWH: f64 = 3.6e6;

/// Accumulator of energies (W·s) and night statistics over a set of buckets.
#[derive(Debug, Clone, Default)]
pub struct Agg {
    pub day_load: f64,
    pub night_load: f64,
    pub solar: f64,
    pub day_import: f64,
    pub night_import: f64,
    pub export: f64,
    pub day_s: f64,
    pub night_s: f64,
    pub peak_night_w: Option<f64>,
    /// (night bucket load W, duration s), for the base-load percentile.
    pub night_loads: Vec<(f64, f64)>,
}

impl Agg {
    pub fn add(&mut self, d: &Derived, dur_s: f64) {
        if d.is_day {
            self.day_load += d.load * dur_s;
            self.day_import += d.import * dur_s;
            self.day_s += dur_s;
        } else {
            self.night_load += d.load * dur_s;
            self.night_import += d.import * dur_s;
            self.night_s += dur_s;
            self.peak_night_w = Some(self.peak_night_w.map_or(d.load, |p| p.max(d.load)));
            self.night_loads.push((d.load, dur_s));
        }
        self.solar += d.solar * dur_s;
        self.export += d.export * dur_s;
    }

    pub fn merge(&mut self, o: &Agg) {
        self.day_load += o.day_load;
        self.night_load += o.night_load;
        self.solar += o.solar;
        self.day_import += o.day_import;
        self.night_import += o.night_import;
        self.export += o.export;
        self.day_s += o.day_s;
        self.night_s += o.night_s;
        if let Some(p) = o.peak_night_w {
            self.peak_night_w = Some(self.peak_night_w.map_or(p, |q| q.max(p)));
        }
        self.night_loads.extend_from_slice(&o.night_loads);
    }

    pub fn is_empty(&self) -> bool {
        self.day_s + self.night_s <= 0.0
    }

    pub fn stats(&self) -> Stats {
        let kwh = |ws: f64| round(ws / WS_PER_KWH, 3);
        let total_load = self.day_load + self.night_load;
        Stats {
            day_load: kwh(self.day_load),
            night_load: kwh(self.night_load),
            total_load: kwh(total_load),
            solar_to_home: kwh(self.solar),
            day_shortfall: kwh(self.day_import),
            night_shortfall: kwh(self.night_import),
            export: kwh(self.export),
            night_covered_by_export_pct: (self.night_load > 0.0)
                .then(|| round((self.export / self.night_load * 100.0).min(100.0), 1)),
            solar_fraction_pct: (total_load > 0.0)
                .then(|| round(self.solar / total_load * 100.0, 1)),
            day_hours: round(self.day_s / 3600.0, 2),
            night_hours: round(self.night_s / 3600.0, 2),
            avg_night_w: (self.night_s > 0.0).then(|| round(self.night_load / self.night_s, 1)),
            peak_night_w: self.peak_night_w.map(|p| round(p, 1)),
            base_load_w: percentile(&self.night_loads, 0.1).map(|p| round(p, 1)),
        }
    }
}

/// kWh / % / W summary of an [`Agg`]. Optional fields are null when undefined (no night data,
/// no load).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Stats {
    pub day_load: f64,
    pub night_load: f64,
    pub total_load: f64,
    pub solar_to_home: f64,
    pub day_shortfall: f64,
    pub night_shortfall: f64,
    pub export: f64,
    pub night_covered_by_export_pct: Option<f64>,
    pub solar_fraction_pct: Option<f64>,
    pub day_hours: f64,
    pub night_hours: f64,
    pub avg_night_w: Option<f64>,
    pub peak_night_w: Option<f64>,
    pub base_load_w: Option<f64>,
}

pub fn round(v: f64, decimals: i32) -> f64 {
    let f = 10f64.powi(decimals);
    (v * f).round() / f
}

/// One report row (a local calendar period that has data).
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    /// Epoch ms of the local period start.
    pub start: i64,
    pub end: i64,
    pub label: String,
    #[serde(flatten)]
    pub stats: Stats,
}

/// Group derived buckets into local calendar periods; returns rows (only periods with data)
/// and the total over all buckets.
pub fn group(buckets: &[Bucket], tz: Tz, p: Period, pv_threshold_w: f64) -> (Vec<Row>, Stats) {
    let mut by: BTreeMap<NaiveDate, Agg> = BTreeMap::new();
    for b in buckets {
        if let Some(d) = derive(b, pv_threshold_w) {
            by.entry(period_date(b.ts, tz, p))
                .or_default()
                .add(&d, b.dur_s);
        }
    }
    let mut total = Agg::default();
    let rows = by
        .iter()
        .map(|(date, a)| {
            total.merge(a);
            Row {
                start: local_midnight(tz, *date).timestamp_millis(),
                end: local_midnight(tz, next_period_date(*date, p)).timestamp_millis(),
                label: period_label(*date, p),
                stats: a.stats(),
            }
        })
        .collect();
    (rows, total.stats())
}

/// One slot of the average 24-h profile.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ProfileSlot {
    /// Minutes after local midnight at which the slot starts.
    pub minute: u32,
    pub label: String,
    pub load_w: Option<f64>,
    pub solar_w: Option<f64>,
    pub import_w: Option<f64>,
    pub export_w: Option<f64>,
    /// Fraction (0..1) of the covered time in this slot that was classified "day".
    pub day_fraction: Option<f64>,
    /// Hours of data that went into the slot.
    pub hours: f64,
}

#[derive(Debug, Clone, Default)]
struct Slot {
    s: f64,
    day_s: f64,
    load: f64,
    solar: f64,
    import: f64,
    export: f64,
}

/// Average 24-h profile by local time of day, in slots of `slot_min` minutes.
pub fn profile(buckets: &[Bucket], tz: Tz, slot_min: u32, pv_threshold_w: f64) -> Vec<ProfileSlot> {
    let n = (1440 / slot_min.max(1)) as usize;
    let mut slots = vec![Slot::default(); n];
    for b in buckets {
        let Some(d) = derive(b, pv_threshold_w) else {
            continue;
        };
        let lt = b.ts.with_timezone(&tz);
        let m = lt.hour() * 60 + lt.minute();
        let i = ((m / slot_min) as usize).min(n - 1);
        let s = &mut slots[i];
        s.s += b.dur_s;
        if d.is_day {
            s.day_s += b.dur_s;
        }
        s.load += d.load * b.dur_s;
        s.solar += d.solar * b.dur_s;
        s.import += d.import * b.dur_s;
        s.export += d.export * b.dur_s;
    }
    slots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let minute = i as u32 * slot_min;
            let avg = |v: f64| (s.s > 0.0).then(|| round(v / s.s, 1));
            ProfileSlot {
                minute,
                label: format!("{:02}:{:02}", minute / 60, minute % 60),
                load_w: avg(s.load),
                solar_w: avg(s.solar),
                import_w: avg(s.import),
                export_w: avg(s.export),
                day_fraction: (s.s > 0.0).then(|| round(s.day_s / s.s, 3)),
                hours: round(s.s / 3600.0, 2),
            }
        })
        .collect()
}

/// Hour × local date matrix of average load / import / solar→home (W).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Heatmap {
    /// Local dates `YYYY-MM-DD` (only dates with data), ascending.
    pub dates: Vec<String>,
    /// `[date_index, hour, load_w, import_w, solar_w]` for every (date, hour) with data.
    pub cells: Vec<[f64; 5]>,
    pub max_load_w: Option<f64>,
}

pub fn heatmap(buckets: &[Bucket], tz: Tz, pv_threshold_w: f64) -> Heatmap {
    // (date, hour) -> (seconds, load·s, import·s, solar·s)
    let mut m: BTreeMap<(NaiveDate, u32), [f64; 4]> = BTreeMap::new();
    for b in buckets {
        let Some(d) = derive(b, pv_threshold_w) else {
            continue;
        };
        let lt = b.ts.with_timezone(&tz);
        let e = m.entry((lt.date_naive(), lt.hour())).or_default();
        e[0] += b.dur_s;
        e[1] += d.load * b.dur_s;
        e[2] += d.import * b.dur_s;
        e[3] += d.solar * b.dur_s;
    }
    let mut dates: Vec<NaiveDate> = m.keys().map(|k| k.0).collect();
    dates.dedup();
    let mut cells = Vec::with_capacity(m.len());
    let mut max_load: Option<f64> = None;
    for ((date, hour), e) in &m {
        if e[0] <= 0.0 {
            continue;
        }
        let di = dates.binary_search(date).unwrap_or(0) as f64;
        let load = round(e[1] / e[0], 1);
        max_load = Some(max_load.map_or(load, |x| x.max(load)));
        cells.push([
            di,
            *hour as f64,
            load,
            round(e[2] / e[0], 1),
            round(e[3] / e[0], 1),
        ]);
    }
    Heatmap {
        dates: dates
            .iter()
            .map(|d| d.format("%Y-%m-%d").to_string())
            .collect(),
        cells,
        max_load_w: max_load,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERTH: Tz = chrono_tz::Australia::Perth;

    fn b(ts: DateTime<Utc>, pv: f64, ac: f64, load: f64, imp: f64, exp: f64) -> Bucket {
        Bucket {
            ts,
            dur_s: 60.0,
            pv: Some(pv),
            ac: Some(ac),
            load: Some(load),
            import: Some(imp),
            export: Some(exp),
        }
    }

    fn t0() -> DateTime<Utc> {
        // 2026-12-07 00:00 Perth (UTC+8)
        Utc.with_ymd_and_hms(2026, 12, 6, 16, 0, 0).unwrap()
    }

    #[test]
    fn classification_uses_threshold() {
        let ts = t0();
        assert!(
            !derive(&b(ts, 50.0, 40.0, 300.0, 260.0, 0.0), 50.0)
                .unwrap()
                .is_day
        );
        assert!(
            derive(&b(ts, 50.1, 40.0, 300.0, 260.0, 0.0), 50.0)
                .unwrap()
                .is_day
        );
        assert!(derive(&b(ts, 120.0, 100.0, 300.0, 200.0, 0.0), 200.0).is_some_and(|d| !d.is_day));
        // pv missing: falls back to ac_power; both missing: night.
        let mut x = b(ts, 0.0, 900.0, 300.0, 0.0, 600.0);
        x.pv = None;
        assert!(derive(&x, 50.0).unwrap().is_day);
        x.ac = None;
        assert!(!derive(&x, 50.0).unwrap().is_day);
    }

    #[test]
    fn solar_to_home_clamping() {
        let ts = t0();
        // Surplus: solar to home = load (ac - export = 1000 > load 600 is clamped).
        let d = derive(&b(ts, 3000.0, 2900.0, 600.0, 0.0, 1900.0), 50.0).unwrap();
        assert_eq!(d.solar, 600.0);
        // Shortfall: solar to home = ac - export.
        let d = derive(&b(ts, 500.0, 480.0, 800.0, 320.0, 0.0), 50.0).unwrap();
        assert_eq!(d.solar, 480.0);
        // Export > ac (measurement skew): never negative.
        let d = derive(&b(ts, 10.0, 5.0, 300.0, 300.0, 20.0), 50.0).unwrap();
        assert_eq!(d.solar, 0.0);
        // No ac_power: load - import.
        let mut x = b(ts, 500.0, 0.0, 800.0, 300.0, 0.0);
        x.ac = None;
        assert_eq!(derive(&x, 50.0).unwrap().solar, 500.0);
        // Import > load: clamped to 0.
        x.import = Some(900.0);
        assert_eq!(derive(&x, 50.0).unwrap().solar, 0.0);
        // No load_power: reconstructed from ac - export + import.
        let mut y = b(ts, 500.0, 480.0, 0.0, 320.0, 0.0);
        y.load = None;
        let d = derive(&y, 50.0).unwrap();
        assert_eq!((d.load, d.solar), (800.0, 480.0));
        y.import = None;
        assert!(derive(&y, 50.0).is_none());
        // Negative / NaN inputs are treated as 0 / missing.
        let mut z = b(ts, 0.0, -5.0, 300.0, 300.0, f64::NAN);
        z.pv = Some(-1.0);
        let d = derive(&z, 50.0).unwrap();
        assert_eq!((d.solar, d.export), (0.0, 0.0));
    }

    #[test]
    fn integration_and_stats() {
        let ts = t0();
        let mut a = Agg::default();
        // 1 h of night at 400 W (60 × 1 min), 1 h of day: load 1000, ac 3000, export 2000.
        for i in 0..60 {
            let w = if i < 6 { 300.0 } else { 400.0 };
            a.add(&derive(&b(ts, 0.0, 0.0, w, w, 0.0), 50.0).unwrap(), 60.0);
            a.add(
                &derive(&b(ts, 3100.0, 3000.0, 1000.0, 0.0, 2000.0), 50.0).unwrap(),
                60.0,
            );
        }
        let s = a.stats();
        assert_eq!(s.day_load, 1.0);
        assert_eq!(s.night_load, 0.39);
        assert_eq!(s.night_shortfall, 0.39);
        assert_eq!(s.day_shortfall, 0.0);
        assert_eq!(s.solar_to_home, 1.0);
        assert_eq!(s.export, 2.0);
        assert_eq!(s.night_covered_by_export_pct, Some(100.0));
        assert_eq!(s.solar_fraction_pct, Some(round(100.0 / 1.39, 1)));
        assert_eq!(s.day_hours, 1.0);
        assert_eq!(s.night_hours, 1.0);
        assert_eq!(s.avg_night_w, Some(390.0));
        assert_eq!(s.peak_night_w, Some(400.0));
        // p10 of 6×300 + 54×400 (equal durations): 6 of 60 minutes are at 300 W.
        assert_eq!(s.base_load_w, Some(300.0));
        // Empty: optional fields are null.
        let e = Agg::default().stats();
        assert!(e.avg_night_w.is_none() && e.solar_fraction_pct.is_none());
        assert!(Agg::default().is_empty());
    }

    #[test]
    fn percentiles() {
        assert_eq!(percentile(&[], 0.1), None);
        assert_eq!(percentile(&[(5.0, 60.0)], 0.1), Some(5.0));
        let eq = [4.0, 1.0, 3.0, 2.0, 5.0].map(|v| (v, 60.0));
        assert_eq!(percentile(&eq, 0.5), Some(3.0));
        assert_eq!(percentile(&eq, 0.1), Some(1.0));
        // A short (partial) bucket barely counts.
        assert_eq!(
            percentile(&[(1.0, 1.0), (2.0, 60.0), (3.0, 60.0)], 0.1),
            Some(2.0)
        );
        assert_eq!(percentile(&[(1.0, 0.0)], 0.1), None);
    }

    #[test]
    fn periods() {
        // 2026-12-06 23:30 UTC = 2026-12-07 07:30 Perth (Monday).
        let ts = Utc.with_ymd_and_hms(2026, 12, 6, 23, 30, 0).unwrap();
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd).unwrap();
        assert_eq!(period_date(ts, PERTH, Period::Day), d(2026, 12, 7));
        assert_eq!(period_date(ts, chrono_tz::UTC, Period::Day), d(2026, 12, 6));
        assert_eq!(period_date(ts, PERTH, Period::Week), d(2026, 12, 7));
        let sun = Utc.with_ymd_and_hms(2026, 12, 13, 15, 59, 0).unwrap(); // Sun 23:59 Perth
        assert_eq!(period_date(sun, PERTH, Period::Week), d(2026, 12, 7));
        assert_eq!(period_date(ts, PERTH, Period::Month), d(2026, 12, 1));
        assert_eq!(
            next_period_date(d(2026, 12, 1), Period::Month),
            d(2027, 1, 1)
        );
        assert_eq!(
            next_period_date(d(2026, 12, 7), Period::Week),
            d(2026, 12, 14)
        );
        assert_eq!(period_start(ts, PERTH, Period::Day), t0());
        assert_eq!(period_label(d(2026, 12, 1), Period::Month), "2026-12");
        // DST: Sydney skips 02:00-03:00 but midnight exists.
        let syd = chrono_tz::Australia::Sydney;
        assert_eq!(
            local_midnight(syd, d(2026, 10, 4)),
            Utc.with_ymd_and_hms(2026, 10, 3, 14, 0, 0).unwrap()
        );
    }

    #[test]
    fn grouping_splits_local_days() {
        let start = t0();
        let mut v = Vec::new();
        // Two local days, 1 bucket per hour, 1 h long: day 06-18 local.
        for h in 0..48 {
            let ts = start + Duration::hours(h);
            let lh = h % 24;
            let pv = if (6..18).contains(&lh) { 2000.0 } else { 0.0 };
            let load = if pv > 0.0 { 1000.0 } else { 500.0 };
            let mut x = b(ts, pv, pv, load, (load - pv).max(0.0), (pv - load).max(0.0));
            x.dur_s = 3600.0;
            v.push(x);
        }
        let (rows, tot) = group(&v, PERTH, Period::Day, 50.0);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].label, "2026-12-07");
        assert_eq!(rows[0].start, start.timestamp_millis());
        assert_eq!(rows[0].end, (start + Duration::days(1)).timestamp_millis());
        assert_eq!(rows[0].stats.day_load, 12.0);
        assert_eq!(rows[0].stats.night_load, 6.0);
        assert_eq!(rows[0].stats.export, 12.0);
        assert_eq!(rows[0].stats.day_hours, 12.0);
        assert_eq!(tot.night_load, 12.0);
        assert_eq!(tot.night_covered_by_export_pct, Some(100.0));
        let (w, wt) = group(&v, PERTH, Period::Week, 50.0);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].stats, wt);
        assert_eq!(wt, tot);

        let p = profile(&v, PERTH, 60, 50.0);
        assert_eq!(p.len(), 24);
        assert_eq!(p[0].load_w, Some(500.0));
        assert_eq!(p[12].day_fraction, Some(1.0));
        assert_eq!(p[12].solar_w, Some(1000.0));
        assert_eq!(p[3].day_fraction, Some(0.0));
        assert_eq!(p[3].hours, 2.0);
        assert_eq!(profile(&v, PERTH, 30, 50.0)[1].load_w, None);

        let h = heatmap(&v, PERTH, 50.0);
        assert_eq!(h.dates, vec!["2026-12-07", "2026-12-08"]);
        assert_eq!(h.cells.len(), 48);
        assert_eq!(h.cells[25], [1.0, 1.0, 500.0, 500.0, 0.0]);
        assert_eq!(h.max_load_w, Some(1000.0));
    }
}
