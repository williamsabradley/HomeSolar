//! Unit 13: forecasting from history (no external services).
//!
//! A day is reduced to a *profile*: one value per local time-of-day bucket (5/15/30/60 min) in
//! the server's time zone. A forecast for a target date combines the profiles of earlier days:
//!
//! - `yesterday`: the day before (the complete day before today when the target is in the future),
//! - `week` / `month`: the per-bucket mean of the last 7 / 30 complete days,
//! - `weekday`: the most recent complete day with the target's weekday (up to 4 weeks back),
//! - `blend`: `0.5·week + 0.3·yesterday + 0.2·month` (weights renormalised over the parts
//!   that have data).
//!
//! Days without (enough) data are skipped and reported through `days`. The band is p10..p90 of
//! the values used for a bucket, or min..max when fewer than 5 days contribute.
//!
//! The same machinery forecasts daily energy totals: a 1-bucket profile per day.
use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use serde::Serialize;
use sqlx::PgPool;

/// Allowed bucket sizes in minutes.
pub const BUCKETS: [u32; 4] = [5, 15, 30, 60];

/// One value per bucket of a local day (`None` = no data).
pub type Profile = Vec<Option<f64>>;
/// Profiles by local date.
pub type History = BTreeMap<NaiveDate, Profile>;

/// A day counts as history only when at least this fraction of its buckets has data.
pub const MIN_COVERAGE: f64 = 0.5;
/// Fewer values than this in a bucket: the band is min..max instead of p10..p90.
pub const PERCENTILE_MIN_DAYS: usize = 5;
/// Blend weights (week, yesterday, month).
pub const BLEND_WEIGHTS: [(Method, f64); 3] = [
    (Method::Week, 0.5),
    (Method::Yesterday, 0.3),
    (Method::Month, 0.2),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    Yesterday,
    Week,
    Month,
    Weekday,
    Blend,
}

impl Method {
    pub const ALL: [Method; 5] = [
        Method::Yesterday,
        Method::Week,
        Method::Month,
        Method::Weekday,
        Method::Blend,
    ];

    pub fn parse(s: &str) -> Option<Method> {
        Some(match s.trim() {
            "yesterday" => Method::Yesterday,
            "week" => Method::Week,
            "month" => Method::Month,
            "weekday" => Method::Weekday,
            "blend" => Method::Blend,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Method::Yesterday => "yesterday",
            Method::Week => "week",
            Method::Month => "month",
            Method::Weekday => "weekday",
            Method::Blend => "blend",
        }
    }

    /// How many days before the "as of" date the method may read.
    pub fn window(self) -> i64 {
        match self {
            Method::Yesterday => 1,
            Method::Week => 7,
            Method::Month | Method::Blend => 30,
            Method::Weekday => 28,
        }
    }
}

/// Candidate history dates (newest first) for forecasting `target` with data known up to (but
/// excluding) `asof`. Only complete days before `asof` are used.
pub fn candidate_days(method: Method, target: NaiveDate, asof: NaiveDate) -> Vec<NaiveDate> {
    let before = |n: i64| {
        (1..=n)
            .map(|i| asof - Duration::days(i))
            .collect::<Vec<_>>()
    };
    match method {
        Method::Yesterday => before(1),
        Method::Week => before(7),
        Method::Month | Method::Blend => before(30),
        Method::Weekday => before(28)
            .into_iter()
            .filter(|d| d.weekday() == target.weekday())
            .collect(),
    }
}

/// Whether a profile has enough data to serve as history.
pub fn usable(p: &Profile) -> bool {
    !p.is_empty()
        && p.iter().filter(|v| v.is_some()).count() as f64 >= MIN_COVERAGE * p.len() as f64
}

/// Linear-interpolated percentile (0..100) of sorted values.
pub fn percentile(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p / 100.0).clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    Some(sorted[lo] + (sorted[hi] - sorted[lo]) * (rank - lo as f64))
}

/// Predicted value and band of one bucket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Slot {
    pub predicted: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

/// Per-bucket mean and band across profiles.
pub fn combine(days: &[&Profile], n: usize) -> Vec<Slot> {
    (0..n)
        .map(|i| {
            let mut vals: Vec<f64> = days
                .iter()
                .filter_map(|p| p.get(i).copied().flatten())
                .filter(|v| v.is_finite())
                .collect();
            if vals.is_empty() {
                return Slot::default();
            }
            vals.sort_by(f64::total_cmp);
            let mean = vals.iter().sum::<f64>() / vals.len() as f64;
            let (low, high) = if vals.len() >= PERCENTILE_MIN_DAYS {
                (percentile(&vals, 10.0), percentile(&vals, 90.0))
            } else {
                (vals.first().copied(), vals.last().copied())
            };
            Slot {
                predicted: Some(mean),
                low,
                high,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Forecast {
    pub slots: Vec<Slot>,
    /// History dates used, newest first.
    pub days: Vec<NaiveDate>,
}

/// Forecast `target` from `hist` with `n` buckets per day, using only complete days before
/// `asof` (normally `min(target, today)`).
pub fn forecast(
    method: Method,
    target: NaiveDate,
    asof: NaiveDate,
    hist: &History,
    n: usize,
) -> Forecast {
    let pick = |m: Method| -> Vec<(NaiveDate, &Profile)> {
        let mut out: Vec<(NaiveDate, &Profile)> = candidate_days(m, target, asof)
            .into_iter()
            .filter_map(|d| hist.get(&d).filter(|p| usable(p)).map(|p| (d, p)))
            .collect();
        if m == Method::Weekday {
            out.truncate(1); // the most recent one only
        }
        out
    };
    let simple = |m: Method| {
        let used = pick(m);
        let profiles: Vec<&Profile> = used.iter().map(|(_, p)| *p).collect();
        Forecast {
            slots: combine(&profiles, n),
            days: used.iter().map(|(d, _)| *d).collect(),
        }
    };
    if method != Method::Blend {
        return simple(method);
    }
    let parts: Vec<(Forecast, f64)> = BLEND_WEIGHTS.iter().map(|&(m, w)| (simple(m), w)).collect();
    // The band spans all the days used (the month window covers the others).
    let all = simple(Method::Month);
    let slots = (0..n)
        .map(|i| {
            let (mut sum, mut wsum) = (0.0, 0.0);
            for (f, w) in &parts {
                if let Some(v) = f.slots[i].predicted {
                    sum += v * w;
                    wsum += w;
                }
            }
            Slot {
                predicted: (wsum > 0.0).then(|| sum / wsum),
                ..all.slots[i]
            }
        })
        .map(|mut s| {
            // Keep the prediction inside its band.
            if let (Some(p), Some(lo), Some(hi)) = (s.predicted, s.low, s.high) {
                s.low = Some(lo.min(p));
                s.high = Some(hi.max(p));
            }
            s
        })
        .collect();
    Forecast {
        slots,
        days: all.days,
    }
}

/// kWh per unit·hour for an energy-capable unit (W or kW), else None.
pub fn energy_factor(unit: &str) -> Option<f64> {
    match unit.trim() {
        "W" | "w" => Some(0.001),
        "kW" | "KW" | "kw" => Some(1.0),
        _ => None,
    }
}

/// Integrate bucket values (power in `unit`) to kWh: Σ v·bucket_h·factor.
pub fn integrate(vals: impl IntoIterator<Item = f64>, bucket_min: u32, factor: f64) -> f64 {
    vals.into_iter().sum::<f64>() * bucket_min as f64 / 60.0 * factor
}

/// Number of buckets in a local day.
pub fn slots_per_day(bucket_min: u32) -> usize {
    (1440 / bucket_min) as usize
}

/// Bucket index of a local time.
pub fn slot_of<T: Timelike>(t: &T, bucket_min: u32) -> usize {
    ((t.hour() * 60 + t.minute()) / bucket_min) as usize
}

/// The buckets of local `date` as (slot, UTC start). Local times that do not exist (DST gap)
/// are skipped; ambiguous ones (DST fold) use the earlier instant.
pub fn day_slots(tz: Tz, date: NaiveDate, bucket_min: u32) -> Vec<(usize, DateTime<Utc>)> {
    let midnight = date.and_hms_opt(0, 0, 0).expect("midnight");
    (0..slots_per_day(bucket_min))
        .filter_map(|i| {
            let local = midnight + Duration::minutes(i as i64 * bucket_min as i64);
            match tz.from_local_datetime(&local) {
                LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => {
                    Some((i, t.with_timezone(&Utc)))
                }
                LocalResult::None => None,
            }
        })
        .collect()
}

/// A tier row: start, mean, sample count.
pub type TierRow = (DateTime<Utc>, f64, f64);

/// Re-bucket tier rows of `width_min` minutes into local-day profiles of `bucket_min` buckets
/// (count-weighted means). A row wider than a bucket (or than 15 min) is spread evenly over the
/// local buckets it covers.
pub fn bucket_rows(rows: &[TierRow], width_min: u32, tz: Tz, bucket_min: u32) -> History {
    let n = slots_per_day(bucket_min);
    let mut acc: BTreeMap<NaiveDate, Vec<(f64, f64)>> = BTreeMap::new();
    // Split rows into pieces of at most 15 min (and at most a bucket), so hourly rows also
    // land correctly in zones whose offset is not a whole hour.
    let piece = bucket_min.min(15).min(width_min).max(1);
    let parts = (width_min / piece).max(1);
    for &(ts, avg, count) in rows {
        if !avg.is_finite() {
            continue;
        }
        let w = if count > 0.0 { count } else { 1.0 } / parts as f64;
        for k in 0..parts {
            let local = (ts + Duration::minutes((k * piece) as i64)).with_timezone(&tz);
            let day = acc
                .entry(local.date_naive())
                .or_insert_with(|| vec![(0.0, 0.0); n]);
            let s = &mut day[slot_of(&local, bucket_min).min(n - 1)];
            s.0 += avg * w;
            s.1 += w;
        }
    }
    acc.into_iter()
        .map(|(d, v)| {
            (
                d,
                v.into_iter()
                    .map(|(s, w)| (w > 0.0).then(|| s / w))
                    .collect(),
            )
        })
        .collect()
}

/// (tier view, row width in minutes) to read for a bucket size, finest first.
pub fn tiers_for(bucket_min: u32) -> &'static [(&'static str, u32)] {
    match bucket_min {
        5 => &[("samples_1m", 1), ("samples_15m", 15)],
        60 => &[("samples_1h", 60), ("samples_15m", 15)],
        _ => &[("samples_15m", 15), ("samples_1h", 60)],
    }
}

/// Load profiles of `tag` for local dates `[first, last]`. Each date comes from the finest
/// tier that covers it well enough; a coarser tier fills only the days before `complete_to`
/// (exclusive) that the finer one lacks (e.g. rolled out). Days from `complete_to` on (a partial
/// today) are read from the finest tier only.
pub async fn load_history(
    pool: &PgPool,
    tag: i32,
    tz: Tz,
    bucket_min: u32,
    first: NaiveDate,
    last: NaiveDate,
    complete_to: NaiveDate,
) -> sqlx::Result<History> {
    let mut out = History::new();
    let (mut lo, mut hi) = (first, last);
    for (i, &(view, width)) in tiers_for(bucket_min).iter().enumerate() {
        if i > 0 {
            // Only the range of days still missing.
            let missing: Vec<NaiveDate> = first
                .iter_days()
                .take_while(|d| *d <= last && *d < complete_to)
                .filter(|d| !out.get(d).is_some_and(usable))
                .collect();
            let (Some(a), Some(b)) = (missing.first(), missing.last()) else {
                break;
            };
            (lo, hi) = (*a, *b);
        }
        let from = crate::energy::local_midnight(tz, lo).with_timezone(&Utc);
        let to = crate::energy::local_midnight(tz, hi + Duration::days(1)).with_timezone(&Utc);
        // `view` is one of a fixed set of names, never user input.
        let rows: Vec<TierRow> = sqlx::query_as(&format!(
            "SELECT bucket, avg, COALESCE(count, 1)::float8 FROM {view}
             WHERE tag_id = $1 AND bucket >= $2 AND bucket < $3 AND avg IS NOT NULL
             ORDER BY bucket"
        ))
        .bind(tag)
        .bind(from)
        .bind(to)
        .fetch_all(pool)
        .await?;
        for (d, p) in bucket_rows(&rows, width, tz, bucket_min) {
            if d < lo || d > hi {
                continue;
            }
            // Keep the finer tier's day unless only the coarser one has enough data.
            let replace = match out.get(&d) {
                None => true,
                Some(q) => !usable(q) && usable(&p),
            };
            if replace {
                out.insert(d, p);
            }
        }
    }
    Ok(out)
}

/// Score of one method over a backtest.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Score {
    pub method: Method,
    /// Days that could be predicted and compared.
    pub days_evaluated: usize,
    /// Mean absolute error per bucket (tag unit, e.g. W).
    pub mae: Option<f64>,
    /// Mean signed error per bucket (predicted − actual).
    pub bias: Option<f64>,
    /// Mean absolute percentage error of the daily total (kWh for W/kW tags, else the daily
    /// mean), over days whose actual total is non-zero.
    pub mape_pct: Option<f64>,
    pub daily: Vec<DayScore>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DayScore {
    pub date: NaiveDate,
    pub predicted: f64,
    pub actual: f64,
}

/// Predict each of `days` from the days before it and compare with what happened.
/// `factor` is the kWh factor (None: compare daily means instead of energy).
pub fn backtest(
    method: Method,
    days: &[NaiveDate],
    hist: &History,
    n: usize,
    bucket_min: u32,
    factor: Option<f64>,
) -> Score {
    let (mut abs, mut signed, mut cnt) = (0.0, 0.0, 0usize);
    let mut apes = vec![];
    let mut daily = vec![];
    for &d in days {
        let Some(actual) = hist.get(&d).filter(|p| usable(p)) else {
            continue;
        };
        let f = forecast(method, d, d, hist, n);
        if f.days.is_empty() {
            continue;
        }
        let pairs: Vec<(f64, f64)> = f
            .slots
            .iter()
            .zip(actual)
            .filter_map(|(s, a)| Some((s.predicted?, (*a)?)))
            .collect();
        if pairs.is_empty() {
            continue;
        }
        for (p, a) in &pairs {
            abs += (p - a).abs();
            signed += p - a;
            cnt += 1;
        }
        let total = |it: &mut dyn Iterator<Item = f64>| match factor {
            Some(k) => integrate(it, bucket_min, k),
            None => it.sum::<f64>() / pairs.len() as f64,
        };
        let pt = total(&mut pairs.iter().map(|x| x.0));
        let at = total(&mut pairs.iter().map(|x| x.1));
        if at.abs() > 1e-9 {
            apes.push((pt - at).abs() / at.abs());
        }
        daily.push(DayScore {
            date: d,
            predicted: pt,
            actual: at,
        });
    }
    let mean = |s: f64, n: usize| (n > 0).then(|| s / n as f64);
    Score {
        method,
        days_evaluated: daily.len(),
        mae: mean(abs, cnt),
        bias: mean(signed, cnt),
        mape_pct: mean(apes.iter().sum::<f64>() * 100.0, apes.len()),
        daily,
    }
}

/// The method with the lowest MAE (ties: earlier in `Method::ALL`).
pub fn best(scores: &[Score]) -> Option<Method> {
    scores
        .iter()
        .filter_map(|s| s.mae.map(|m| (s.method, m)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|x| x.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    fn flat(v: f64, n: usize) -> Profile {
        vec![Some(v); n]
    }

    /// History where day i before `asof` has value i (1 = yesterday).
    fn ramp(asof: NaiveDate, days: i64, n: usize) -> History {
        (1..=days)
            .map(|i| (asof - Duration::days(i), flat(i as f64, n)))
            .collect()
    }

    #[test]
    fn methods_parse_and_windows() {
        for m in Method::ALL {
            assert_eq!(Method::parse(m.name()), Some(m));
        }
        assert_eq!(Method::parse("nope"), None);
        let t = d("2026-12-10"); // a Thursday
        assert_eq!(
            candidate_days(Method::Yesterday, t, t),
            vec![d("2026-12-09")]
        );
        assert_eq!(candidate_days(Method::Week, t, t).len(), 7);
        assert_eq!(candidate_days(Method::Month, t, t).len(), 30);
        // Tomorrow, as of today: yesterday = today's previous day, never the incomplete today.
        let today = d("2026-12-09");
        assert_eq!(
            candidate_days(Method::Yesterday, t, today),
            vec![d("2026-12-08")]
        );
        let wd = candidate_days(Method::Weekday, t, today);
        assert_eq!(wd[0], d("2026-12-03"));
        assert!(wd.iter().all(|x| x.weekday() == t.weekday()));
        assert_eq!(wd.len(), 4);
    }

    #[test]
    fn profile_averaging_and_missing_days() {
        let t = d("2026-12-10");
        let mut h = ramp(t, 7, 4);
        // Day 3 missing, day 5 too sparse to count.
        h.remove(&(t - Duration::days(3)));
        h.insert(t - Duration::days(5), vec![Some(5.0), None, None, None]);
        let f = forecast(Method::Week, t, t, &h, 4);
        assert_eq!(f.days.len(), 5);
        // mean of 1,2,4,6,7
        assert_eq!(f.slots[0].predicted, Some(4.0));
        // A missing bucket inside a used day is skipped, not counted as 0.
        h.insert(
            t - Duration::days(1),
            vec![None, Some(1.0), Some(1.0), Some(1.0)],
        );
        let f = forecast(Method::Week, t, t, &h, 4);
        assert_eq!(f.slots[0].predicted, Some((2.0 + 4.0 + 6.0 + 7.0) / 4.0));
        // Nothing at all.
        let f = forecast(Method::Yesterday, t, t, &History::new(), 4);
        assert!(f.days.is_empty());
        assert_eq!(f.slots, vec![Slot::default(); 4]);
    }

    #[test]
    fn percentile_band() {
        let v: Vec<f64> = (0..=10).map(f64::from).collect();
        assert_eq!(percentile(&v, 10.0), Some(1.0));
        assert_eq!(percentile(&v, 90.0), Some(9.0));
        assert_eq!(percentile(&[1.0, 3.0], 50.0), Some(2.0));
        assert_eq!(percentile(&[], 50.0), None);
        // >= 5 days: p10..p90.
        let t = d("2026-12-10");
        let h = ramp(t, 11, 1);
        let f = forecast(Method::Month, t, t, &h, 1);
        assert_eq!(f.slots[0].predicted, Some(6.0));
        assert!((f.slots[0].low.unwrap() - 2.0).abs() < 1e-9);
        assert!((f.slots[0].high.unwrap() - 10.0).abs() < 1e-9);
        // < 5 days: min..max.
        let h = ramp(t, 3, 1);
        let f = forecast(Method::Week, t, t, &h, 1);
        assert_eq!(f.slots[0].low, Some(1.0));
        assert_eq!(f.slots[0].high, Some(3.0));
    }

    #[test]
    fn blend_weights() {
        let t = d("2026-12-10");
        let h = ramp(t, 30, 2);
        let f = forecast(Method::Blend, t, t, &h, 2);
        // week mean 4, yesterday 1, month mean 15.5
        let want = 0.5 * 4.0 + 0.3 * 1.0 + 0.2 * 15.5;
        assert!((f.slots[0].predicted.unwrap() - want).abs() < 1e-9);
        assert_eq!(f.days.len(), 30);
        // Yesterday missing: renormalise over week and month.
        let mut h2 = h.clone();
        h2.remove(&(t - Duration::days(1)));
        let f = forecast(Method::Blend, t, t, &h2, 2);
        let week = (2..=7).sum::<i32>() as f64 / 6.0;
        let month = (2..=30).sum::<i32>() as f64 / 29.0;
        let want = (0.5 * week + 0.2 * month) / 0.7;
        assert!((f.slots[1].predicted.unwrap() - want).abs() < 1e-9);
        let s = f.slots[1];
        assert!(s.low.unwrap() <= s.predicted.unwrap() && s.predicted.unwrap() <= s.high.unwrap());
    }

    #[test]
    fn weekday_uses_latest_available() {
        let t = d("2026-12-10");
        let mut h = ramp(t, 28, 1);
        assert_eq!(
            forecast(Method::Weekday, t, t, &h, 1).slots[0].predicted,
            Some(7.0)
        );
        h.remove(&(t - Duration::days(7)));
        let f = forecast(Method::Weekday, t, t, &h, 1);
        assert_eq!(f.days, vec![t - Duration::days(14)]);
        assert_eq!(f.slots[0].predicted, Some(14.0));
    }

    #[test]
    fn bucket_alignment_perth() {
        let tz: Tz = "Australia/Perth".parse().unwrap();
        let date = d("2026-12-07");
        let s = day_slots(tz, date, 15);
        assert_eq!(s.len(), 96);
        // Local midnight in Perth (UTC+8) is 16:00 UTC the previous day.
        assert_eq!(s[0].1.to_rfc3339(), "2026-12-06T16:00:00+00:00");
        assert_eq!(s[95].1.to_rfc3339(), "2026-12-07T15:45:00+00:00");
        // Rows at UTC 1-minute buckets land in the local-day slot containing them.
        let rows: Vec<TierRow> = (0..30)
            .map(|i| (s[0].1 + Duration::minutes(i), i as f64, 1.0))
            .collect();
        let h = bucket_rows(&rows, 1, tz, 15);
        let p = &h[&date];
        assert_eq!(p[0], Some(7.0)); // mean 0..14
        assert_eq!(p[1], Some(22.0)); // mean 15..29
        assert_eq!(p[2], None);
        // The row before local midnight belongs to the previous day.
        let h = bucket_rows(&[(s[0].1 - Duration::minutes(1), 1.0, 1.0)], 1, tz, 15);
        assert_eq!(h[&d("2026-12-06")][95], Some(1.0));
        // Count-weighted means; wide rows spread over the buckets they cover.
        let h = bucket_rows(&[(s[4].1, 10.0, 3.0), (s[4].1, 20.0, 1.0)], 15, tz, 15);
        assert_eq!(h[&date][4], Some(12.5));
        let h = bucket_rows(&[(s[4].1, 8.0, 15.0)], 15, tz, 5);
        assert_eq!(&h[&date][12..15], &[Some(8.0); 3]);
        let h = bucket_rows(&[(s[4].1, 8.0, 15.0), (s[5].1, 4.0, 15.0)], 15, tz, 60);
        assert_eq!(h[&date][1], Some(6.0));
    }

    #[test]
    fn half_hour_zone_hourly_rows() {
        // Adelaide (UTC+10:30 in summer): a UTC-hour row covers two local hours by halves.
        let tz: Tz = "Australia/Adelaide".parse().unwrap();
        let date = d("2026-12-07");
        let s = day_slots(tz, date, 60);
        let row_start = s[10].1 + Duration::minutes(30); // local 10:30
        let h = bucket_rows(&[(row_start, 100.0, 60.0)], 60, tz, 60);
        assert_eq!(h[&date][10], Some(100.0));
        assert_eq!(h[&date][11], Some(100.0));
        let h = bucket_rows(
            &[
                (row_start, 100.0, 60.0),
                (row_start + Duration::hours(1), 200.0, 60.0),
            ],
            60,
            tz,
            60,
        );
        assert_eq!(h[&date][11], Some(150.0));
    }

    #[test]
    fn dst_day_slots() {
        // Sydney: clocks go 02:00 -> 03:00 on 2026-10-04 (23 h day).
        let tz: Tz = "Australia/Sydney".parse().unwrap();
        let s = day_slots(tz, d("2026-10-04"), 60);
        assert_eq!(s.len(), 23);
        assert!(s.iter().all(|(i, _)| *i != 2));
    }

    #[test]
    fn kwh_integration() {
        assert_eq!(energy_factor("W"), Some(0.001));
        assert_eq!(energy_factor("kW"), Some(1.0));
        assert_eq!(energy_factor("V"), None);
        // 1000 W for 24 h at 15-min buckets = 24 kWh.
        assert!((integrate(vec![1000.0; 96], 15, 0.001) - 24.0).abs() < 1e-9);
        assert!((integrate(vec![2.0; 4], 15, 1.0) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn backtest_scores() {
        let t = d("2026-12-20");
        // Constant days: every method is exact.
        let h: History = (0..40)
            .map(|i| (t - Duration::days(i), flat(100.0, 4)))
            .collect();
        let days: Vec<NaiveDate> = (0..5).map(|i| t - Duration::days(i)).collect();
        let s = backtest(Method::Week, &days, &h, 4, 15, Some(0.001));
        assert_eq!(s.days_evaluated, 5);
        assert_eq!(s.mae, Some(0.0));
        assert_eq!(s.mape_pct, Some(0.0));
        // Growing days: yesterday is closest, month furthest; bias negative.
        let h: History = (0..40)
            .map(|i| (t - Duration::days(i), flat(1000.0 - 10.0 * i as f64, 4)))
            .collect();
        let scores: Vec<Score> = Method::ALL
            .iter()
            .map(|&m| backtest(m, &days, &h, 4, 15, Some(0.001)))
            .collect();
        let y = &scores[0];
        assert!((y.mae.unwrap() - 10.0).abs() < 1e-9);
        assert!((y.bias.unwrap() + 10.0).abs() < 1e-9);
        assert_eq!(best(&scores), Some(Method::Yesterday));
        assert!(scores[2].mae.unwrap() > scores[1].mae.unwrap());
        // Daily totals: 4 buckets × 15 min.
        let ds = &y.daily[0];
        assert!((ds.actual - 1.0).abs() < 1e-9);
        assert!((ds.predicted - 0.99).abs() < 1e-9);
        // A day without history before it is not evaluated.
        let s = backtest(Method::Week, &[t - Duration::days(39)], &h, 4, 15, None);
        assert_eq!(s.days_evaluated, 0);
        assert_eq!(s.mae, None);
    }
}
