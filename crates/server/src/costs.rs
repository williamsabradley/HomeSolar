//! Unit 15: electricity costs and savings (pure logic; routes in `routes/costs.rs`).
//!
//! A [`Tariff`] prices energy per interval of local time. Callers turn power buckets into
//! [`Interval`]s (kWh per interval, stamped with the interval's local start time), then
//! [`price_days`] produces one [`Totals`] per local calendar day:
//! - import cost = import kWh × the first matching import period's rate,
//! - export credit = export kWh × the first matching export period's rate (0 if none matches),
//!   with `export_daily_cap_kwh` applied in time order within each local day,
//! - supply = `supply_c_per_day` once per local day that has any data,
//! - "without solar" = load kWh × import rate + supply,
//! - avoided import = solar-to-home kWh × import rate.
//!
//! All money inside this module is in cents (unrounded); [`Totals::row`] converts to dollars
//! rounded to cents.
use std::collections::BTreeMap;

use chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};

/// Settings key holding the active [`Tariff`].
pub const SETTINGS_KEY: &str = "tariff";

pub const RATES_NOTE: &str =
    "Rates from third-party summaries of Synergy 2026-27 prices; check against your bill";

const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImportPeriod {
    pub name: String,
    pub c_per_kwh: f64,
    /// Local weekdays the period applies to, 0 = Monday … 6 = Sunday. The day is that of the
    /// interval itself, so the after-midnight part of a wrapping period uses the next day.
    pub days: Vec<u8>,
    /// "HH:MM" local, inclusive.
    pub start: String,
    /// "HH:MM" local, exclusive; "24:00" allowed. `end <= start` wraps past midnight and
    /// `end == start` means the whole day.
    pub end: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExportPeriod {
    pub name: String,
    pub c_per_kwh: f64,
    pub start: String,
    pub end: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Tariff {
    pub plan_name: String,
    #[serde(default = "aud")]
    pub currency: String,
    #[serde(default = "yes")]
    pub gst_included: bool,
    pub supply_c_per_day: f64,
    pub import_periods: Vec<ImportPeriod>,
    #[serde(default)]
    pub export_periods: Vec<ExportPeriod>,
    #[serde(default)]
    pub export_daily_cap_kwh: Option<f64>,
    /// "YYYY-MM-DD" (informational: the active tariff prices all history).
    pub effective_from: String,
    #[serde(default)]
    pub note: String,
}

fn aud() -> String {
    "AUD".into()
}
fn yes() -> bool {
    true
}

/// Parse "HH:MM" into minutes since midnight (0..=1440; "24:00" only when `allow_24`).
pub fn parse_hhmm(s: &str, allow_24: bool) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    if m > 59 {
        return None;
    }
    let v = h * 60 + m;
    (h < 24 || (allow_24 && v == 1440)).then_some(v)
}

/// Does the local minute-of-day `m` fall in [start, end) (wrapping, start == end = all day)?
fn in_window(m: u32, start: u32, end: u32) -> bool {
    let end = end % 1440;
    let start = start % 1440;
    match start.cmp(&end) {
        std::cmp::Ordering::Equal => true,
        std::cmp::Ordering::Less => m >= start && m < end,
        std::cmp::Ordering::Greater => m >= start || m < end,
    }
}

fn window(start: &str, end: &str) -> (u32, u32) {
    (
        parse_hhmm(start, false).unwrap_or(0),
        parse_hhmm(end, true).unwrap_or(0),
    )
}

impl ImportPeriod {
    pub fn matches(&self, weekday: u8, minute: u32) -> bool {
        let (s, e) = window(&self.start, &self.end);
        self.days.contains(&weekday) && in_window(minute, s, e)
    }
}

impl ExportPeriod {
    pub fn matches(&self, minute: u32) -> bool {
        let (s, e) = window(&self.start, &self.end);
        in_window(minute, s, e)
    }
}

fn weekday_minute(t: NaiveDateTime) -> (u8, u32) {
    (
        t.weekday().num_days_from_monday() as u8,
        t.hour() * 60 + t.minute(),
    )
}

impl Tariff {
    /// Import rate (c/kWh) at local time `t`; first match wins. 0 if nothing matches (a
    /// validated tariff always matches).
    pub fn import_rate(&self, t: NaiveDateTime) -> f64 {
        let (d, m) = weekday_minute(t);
        self.import_periods
            .iter()
            .find(|p| p.matches(d, m))
            .map_or(0.0, |p| p.c_per_kwh)
    }

    /// Export rate (c/kWh) at local time `t`; first match wins, 0 when no period matches.
    pub fn export_rate(&self, t: NaiveDateTime) -> f64 {
        let (_, m) = weekday_minute(t);
        self.export_periods
            .iter()
            .find(|p| p.matches(m))
            .map_or(0.0, |p| p.c_per_kwh)
    }

    /// "Peak" export = the highest export rate, when the tariff has more than one rate.
    fn export_peak_rate(&self) -> Option<f64> {
        let (lo, hi) = self.export_rate_range()?;
        (hi > lo).then_some(hi)
    }

    /// (min, max) export rate over the day, counting uncovered minutes as 0 c.
    pub fn export_rate_range(&self) -> Option<(f64, f64)> {
        if self.export_periods.is_empty() {
            return None;
        }
        let d = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(); // any day
        let rates: Vec<f64> = (0..1440)
            .map(|m| self.export_rate(d.and_hms_opt(m / 60, m % 60, 0).unwrap()))
            .collect();
        let lo = rates.iter().cloned().fold(f64::INFINITY, f64::min);
        let hi = rates.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        Some((lo, hi))
    }

    /// Time-weighted mean import rate over a week (c/kWh).
    pub fn mean_import_rate(&self) -> f64 {
        let monday = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap();
        let mut sum = 0.0;
        for d in 0..7 {
            let day = monday + Duration::days(d);
            for m in (0..1440).step_by(15) {
                sum += self.import_rate(day.and_hms_opt(m / 60, m % 60, 0).unwrap());
            }
        }
        sum / (7.0 * 96.0)
    }

    /// Validate shape, ranges and 24×7 import coverage. Errors are user-facing messages.
    pub fn validate(&mut self) -> Result<(), String> {
        self.plan_name = self.plan_name.trim().to_string();
        if self.plan_name.is_empty() {
            return Err("plan_name must not be empty".into());
        }
        self.currency = self.currency.trim().to_uppercase();
        if self.currency.is_empty() {
            self.currency = aud();
        }
        let rate_ok = |c: f64| c.is_finite() && (0.0..=1000.0).contains(&c);
        if !self.supply_c_per_day.is_finite() || !(0.0..=10000.0).contains(&self.supply_c_per_day) {
            return Err("supply_c_per_day must be between 0 and 10000 c/day".into());
        }
        if NaiveDate::parse_from_str(self.effective_from.trim(), "%Y-%m-%d").is_err() {
            return Err(format!(
                "effective_from {:?} must be a date YYYY-MM-DD",
                self.effective_from
            ));
        }
        self.effective_from = self.effective_from.trim().to_string();
        if let Some(cap) = self.export_daily_cap_kwh {
            if !cap.is_finite() || cap < 0.0 {
                return Err("export_daily_cap_kwh must be a number ≥ 0 or null".into());
            }
        }
        if self.import_periods.is_empty() {
            return Err("at least one import period is required".into());
        }
        for (i, p) in self.import_periods.iter_mut().enumerate() {
            let what = format!("import period {} ({:?})", i + 1, p.name);
            p.name = p.name.trim().to_string();
            if p.name.is_empty() {
                return Err(format!("import period {} needs a name", i + 1));
            }
            if !rate_ok(p.c_per_kwh) {
                return Err(format!("{what}: c_per_kwh must be between 0 and 1000"));
            }
            check_times(&what, &mut p.start, &mut p.end)?;
            if p.days.is_empty() {
                return Err(format!("{what}: choose at least one day"));
            }
            if let Some(d) = p.days.iter().find(|d| **d > 6) {
                return Err(format!("{what}: day {d} is not 0 (Mon) … 6 (Sun)"));
            }
            p.days.sort_unstable();
            p.days.dedup();
        }
        for (i, p) in self.export_periods.iter_mut().enumerate() {
            let what = format!("export period {} ({:?})", i + 1, p.name);
            p.name = p.name.trim().to_string();
            if p.name.is_empty() {
                return Err(format!("export period {} needs a name", i + 1));
            }
            if !rate_ok(p.c_per_kwh) {
                return Err(format!("{what}: c_per_kwh must be between 0 and 1000"));
            }
            check_times(&what, &mut p.start, &mut p.end)?;
        }
        let gaps = self.import_gaps();
        if !gaps.is_empty() {
            let shown: Vec<_> = gaps.iter().take(6).cloned().collect();
            let more = if gaps.len() > 6 {
                format!(" and {} more", gaps.len() - 6)
            } else {
                String::new()
            };
            return Err(format!(
                "import periods must cover every minute of every day; not covered: {}{more}",
                shown.join(", ")
            ));
        }
        Ok(())
    }

    /// Uncovered import windows as "Mon 00:00–07:00" (per day, merged).
    pub fn import_gaps(&self) -> Vec<String> {
        let mut out = vec![];
        for d in 0..7u8 {
            let mut m = 0;
            while m < 1440 {
                if self.import_periods.iter().any(|p| p.matches(d, m)) {
                    m += 1;
                    continue;
                }
                let s = m;
                while m < 1440 && !self.import_periods.iter().any(|p| p.matches(d, m)) {
                    m += 1;
                }
                out.push(format!("{} {}–{}", DAY_NAMES[d as usize], hhmm(s), hhmm(m)));
            }
        }
        out
    }
}

fn hhmm(m: u32) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

fn check_times(what: &str, start: &mut String, end: &mut String) -> Result<(), String> {
    let s = parse_hhmm(start, false)
        .ok_or_else(|| format!("{what}: start {start:?} must be HH:MM (00:00–23:59)"))?;
    let e = parse_hhmm(end, true)
        .ok_or_else(|| format!("{what}: end {end:?} must be HH:MM (00:00–24:00)"))?;
    *start = hhmm(s);
    *end = hhmm(e);
    Ok(())
}

fn all_days() -> Vec<u8> {
    (0..7).collect()
}

fn a1_import() -> Vec<ImportPeriod> {
    vec![ImportPeriod {
        name: "Any time".into(),
        c_per_kwh: 33.26,
        days: all_days(),
        start: "00:00".into(),
        end: "00:00".into(),
    }]
}

fn debs_export() -> Vec<ExportPeriod> {
    vec![
        ExportPeriod {
            name: "Peak (3pm–9pm)".into(),
            c_per_kwh: 10.0,
            start: "15:00".into(),
            end: "21:00".into(),
        },
        ExportPeriod {
            name: "Off-peak".into(),
            c_per_kwh: 2.0,
            start: "21:00".into(),
            end: "15:00".into(),
        },
    ]
}

/// Default: Synergy Home Plan (A1) imports + DEBS buyback, 2026-27.
pub fn default_tariff() -> Tariff {
    Tariff {
        plan_name: "Synergy Home Plan (A1) + DEBS 2026-27".into(),
        currency: aud(),
        gst_included: true,
        supply_c_per_day: 119.24,
        import_periods: a1_import(),
        export_periods: debs_export(),
        export_daily_cap_kwh: Some(50.0),
        effective_from: "2026-07-01".into(),
        note: RATES_NOTE.into(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Which part of the tariff the preset is meant to replace: "all", "import" (plan name,
    /// supply charge, import periods) or "export" (export periods and daily cap).
    pub applies: &'static str,
    /// True when the rates are placeholders that must be replaced with the owner's own.
    pub placeholder: bool,
    pub tariff: Tariff,
}

fn all_day_period(name: &str, c: f64, start: &str, end: &str) -> ImportPeriod {
    ImportPeriod {
        name: name.into(),
        c_per_kwh: c,
        days: all_days(),
        start: start.into(),
        end: end.into(),
    }
}

/// Synergy Midday Saver 2026-27 (needs an advanced meter) with DEBS exports.
pub fn midday_saver() -> Tariff {
    Tariff {
        plan_name: "Synergy Midday Saver + DEBS 2026-27".into(),
        supply_c_per_day: 132.78,
        import_periods: vec![
            all_day_period("Super off-peak", 8.85, "09:00", "15:00"),
            all_day_period("Peak", 55.33, "15:00", "21:00"),
            all_day_period("Off-peak", 24.34, "21:00", "09:00"),
        ],
        ..default_tariff()
    }
}

/// Midday Saver with the EV Add On: 23:00–06:00 at 19.92 c/kWh. Listed first so it overrides
/// off-peak in that window (first match wins).
pub fn ev_add_on() -> Tariff {
    let mut t = midday_saver();
    t.plan_name = "Synergy Midday Saver + EV Add On + DEBS 2026-27".into();
    t.import_periods
        .insert(0, all_day_period("EV (11pm–6am)", 19.92, "23:00", "06:00"));
    t
}

pub fn presets() -> Vec<Preset> {
    let a1 = Tariff {
        plan_name: "Synergy Home Plan (A1) 2026-27".into(),
        export_periods: vec![],
        export_daily_cap_kwh: None,
        ..default_tariff()
    };
    let debs = Tariff {
        plan_name: "Synergy DEBS buyback".into(),
        ..default_tariff()
    };
    let p = all_day_period;
    let tou = Tariff {
        plan_name: "Custom time-of-use (placeholder rates)".into(),
        supply_c_per_day: 0.0,
        import_periods: vec![
            p("Peak (placeholder)", 0.0, "15:00", "21:00"),
            p("Super off-peak (placeholder)", 0.0, "09:00", "15:00"),
            p("Off-peak (placeholder)", 0.0, "21:00", "09:00"),
        ],
        note: "PLACEHOLDER rates (0 c), not Synergy figures: enter the rates and supply charge from your own plan.".into(),
        ..default_tariff()
    };
    vec![
        Preset {
            id: "synergy_a1_debs",
            name: "Synergy Home Plan (A1) + DEBS 2026-27 (default)",
            description: "33.26 c/kWh any time, supply 119.24 c/day (GST incl.); DEBS exports 10 c/kWh 3pm–9pm, 2 c/kWh otherwise, 50 kWh/day cap.",
            applies: "all",
            placeholder: false,
            tariff: default_tariff(),
        },
        Preset {
            id: "synergy_midday_saver",
            name: "Synergy Midday Saver + DEBS 2026-27",
            description: "Every day: super off-peak 9am–3pm 8.85 c/kWh, peak 3pm–9pm 55.33 c/kWh, off-peak 9pm–9am 24.34 c/kWh; supply 132.78 c/day (GST incl.); DEBS exports. Requires an advanced meter.",
            applies: "all",
            placeholder: false,
            tariff: midday_saver(),
        },
        Preset {
            id: "synergy_ev_add_on",
            name: "Synergy Midday Saver + EV Add On + DEBS 2026-27",
            description: "Midday Saver plus 11pm–6am at 19.92 c/kWh (overrides off-peak in that window); DEBS exports. Requires an advanced meter.",
            applies: "all",
            placeholder: false,
            tariff: ev_add_on(),
        },
        Preset {
            id: "synergy_a1",
            name: "Synergy Home Plan (A1) 2026-27",
            description: "Imports only: 33.26 c/kWh flat any time, supply 119.24 c/day (GST incl.), effective 2026-07-01.",
            applies: "import",
            placeholder: false,
            tariff: a1,
        },
        Preset {
            id: "synergy_debs",
            name: "Synergy DEBS buyback",
            description: "Exports only: 10 c/kWh 3pm–9pm, 2 c/kWh otherwise, credited up to 50 kWh per day.",
            applies: "export",
            placeholder: false,
            tariff: debs,
        },
        Preset {
            id: "custom_tou",
            name: "Custom time-of-use (template)",
            description: "Peak / off-peak / super off-peak template with PLACEHOLDER 0 c rates: not Synergy figures. Fill in your own rates.",
            applies: "import",
            placeholder: true,
            tariff: tou,
        },
    ]
}

/// Energy over one interval, stamped with its local start time.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Interval {
    pub local: NaiveDateTime,
    pub import_kwh: f64,
    pub export_kwh: f64,
    pub load_kwh: f64,
    pub solar_to_home_kwh: f64,
}

/// Mean powers (W) over one bucket; any may be missing.
#[derive(Debug, Clone, Copy, Default)]
pub struct Powers {
    pub import_w: Option<f64>,
    pub export_w: Option<f64>,
    pub load_w: Option<f64>,
    pub ac_w: Option<f64>,
}

impl Powers {
    /// kWh over `hours`. Missing import/export count as 0; missing load falls back to
    /// ac + import − export. solar_to_home = max(0, min(load, ac − export)), or
    /// max(0, load − import) when ac is missing.
    pub fn interval(&self, local: NaiveDateTime, hours: f64) -> Interval {
        let pos = |w: Option<f64>| w.filter(|v| v.is_finite()).unwrap_or(0.0).max(0.0);
        let imp = pos(self.import_w);
        let exp = pos(self.export_w);
        let ac = self.ac_w.filter(|v| v.is_finite()).map(|v| v.max(0.0));
        let load = match (self.load_w.filter(|v| v.is_finite()), ac) {
            (Some(l), _) => l.max(0.0),
            (None, Some(a)) => (a + imp - exp).max(0.0),
            (None, None) => 0.0,
        };
        let s2h = match ac {
            Some(a) => load.min(a - exp).max(0.0),
            None => (load - imp).max(0.0),
        };
        let k = hours / 1000.0;
        Interval {
            local,
            import_kwh: imp * k,
            export_kwh: exp * k,
            load_kwh: load * k,
            solar_to_home_kwh: s2h * k,
        }
    }
}

/// Sums over one or more local days. Money in cents.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    pub import_kwh: f64,
    pub export_kwh: f64,
    pub load_kwh: f64,
    pub solar_to_home_kwh: f64,
    pub export_peak_kwh: f64,
    pub export_offpeak_kwh: f64,
    pub import_c: f64,
    pub supply_c: f64,
    pub export_c: f64,
    /// load × import rate (the energy part of the "without solar" bill).
    pub load_c: f64,
    /// solar_to_home × import rate.
    pub avoided_c: f64,
    pub days: u32,
}

impl Totals {
    pub fn add(&mut self, o: &Totals) {
        self.import_kwh += o.import_kwh;
        self.export_kwh += o.export_kwh;
        self.load_kwh += o.load_kwh;
        self.solar_to_home_kwh += o.solar_to_home_kwh;
        self.export_peak_kwh += o.export_peak_kwh;
        self.export_offpeak_kwh += o.export_offpeak_kwh;
        self.import_c += o.import_c;
        self.supply_c += o.supply_c;
        self.export_c += o.export_c;
        self.load_c += o.load_c;
        self.avoided_c += o.avoided_c;
        self.days += o.days;
    }
    /// import + supply − export credit (cents).
    pub fn net_c(&self) -> f64 {
        self.import_c + self.supply_c - self.export_c
    }
    pub fn without_solar_c(&self) -> f64 {
        self.load_c + self.supply_c
    }
    pub fn savings_c(&self) -> f64 {
        self.without_solar_c() - self.net_c()
    }
    pub fn row(&self) -> Amounts {
        Amounts {
            import_kwh: kwh(self.import_kwh),
            export_kwh: kwh(self.export_kwh),
            load_kwh: kwh(self.load_kwh),
            solar_to_home_kwh: kwh(self.solar_to_home_kwh),
            import_cost: dollars(self.import_c),
            supply_cost: dollars(self.supply_c),
            export_credit: dollars(self.export_c),
            net_cost: dollars(self.net_c()),
            without_solar_cost: dollars(self.without_solar_c()),
            savings: dollars(self.savings_c()),
            avoided_import: dollars(self.avoided_c),
            export_peak_kwh: kwh(self.export_peak_kwh),
            export_offpeak_kwh: kwh(self.export_offpeak_kwh),
            days: self.days,
        }
    }
}

/// Cents → dollars rounded to cents.
pub fn dollars(c: f64) -> f64 {
    (c.round()) / 100.0
}
fn kwh(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Output amounts: kWh (3 decimals) and dollars (rounded to cents).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Amounts {
    pub import_kwh: f64,
    pub export_kwh: f64,
    pub load_kwh: f64,
    pub solar_to_home_kwh: f64,
    pub import_cost: f64,
    pub supply_cost: f64,
    pub export_credit: f64,
    pub net_cost: f64,
    pub without_solar_cost: f64,
    pub savings: f64,
    pub avoided_import: f64,
    pub export_peak_kwh: f64,
    pub export_offpeak_kwh: f64,
    /// Local days with data (each charged one day of supply).
    pub days: u32,
}

/// Price intervals into per-local-day totals. Intervals are processed in time order so the
/// export cap credits the earliest exports of each day.
pub fn price_days(tariff: &Tariff, intervals: &[Interval]) -> BTreeMap<NaiveDate, Totals> {
    let mut sorted: Vec<&Interval> = intervals.iter().collect();
    sorted.sort_by_key(|i| i.local);
    let peak = tariff.export_peak_rate();
    let cap = tariff.export_daily_cap_kwh;
    let mut out: BTreeMap<NaiveDate, Totals> = BTreeMap::new();
    for iv in sorted {
        let t = out.entry(iv.local.date()).or_insert_with(|| Totals {
            supply_c: tariff.supply_c_per_day,
            days: 1,
            ..Default::default()
        });
        let ir = tariff.import_rate(iv.local);
        let er = tariff.export_rate(iv.local);
        let credited = match cap {
            Some(c) => iv.export_kwh.min((c - t.export_kwh).max(0.0)),
            None => iv.export_kwh,
        };
        t.import_kwh += iv.import_kwh;
        t.export_kwh += iv.export_kwh;
        t.load_kwh += iv.load_kwh;
        t.solar_to_home_kwh += iv.solar_to_home_kwh;
        if peak.is_some_and(|p| er >= p) {
            t.export_peak_kwh += iv.export_kwh;
        } else {
            t.export_offpeak_kwh += iv.export_kwh;
        }
        t.import_c += iv.import_kwh * ir;
        t.export_c += credited * er;
        t.load_c += iv.load_kwh * ir;
        t.avoided_c += iv.solar_to_home_kwh * ir;
    }
    out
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
    /// Start of the local calendar period containing `d` (weeks start Monday).
    pub fn start(self, d: NaiveDate) -> NaiveDate {
        match self {
            Period::Day => d,
            Period::Week => d - Duration::days(d.weekday().num_days_from_monday() as i64),
            Period::Month => d.with_day(1).unwrap(),
            Period::Year => NaiveDate::from_ymd_opt(d.year(), 1, 1).unwrap(),
        }
    }
    /// Start of the next period (exclusive end).
    pub fn next(self, start: NaiveDate) -> NaiveDate {
        match self {
            Period::Day => start + Duration::days(1),
            Period::Week => start + Duration::days(7),
            Period::Month => start + Months::new(1),
            Period::Year => start + Months::new(12),
        }
    }
    /// Default first period start (same as /api/energy): day → last 31 days, week → 12,
    /// month → 12; year → None (all data).
    pub fn default_from(self, today: NaiveDate) -> Option<NaiveDate> {
        match self {
            Period::Day => Some(today - Duration::days(30)),
            Period::Week => Some(self.start(today) - Duration::days(7 * 11)),
            Period::Month => Some(self.start(today) - Months::new(11)),
            Period::Year => None,
        }
    }
    pub fn label(self, start: NaiveDate) -> String {
        match self {
            Period::Day | Period::Week => start.format("%Y-%m-%d").to_string(),
            Period::Month => start.format("%Y-%m").to_string(),
            Period::Year => start.format("%Y").to_string(),
        }
    }
}

/// Roll per-day totals into periods: [(period start, totals)] for every period from
/// `first` up to and including the one containing `last` (empty periods included).
pub fn roll_up(
    days: &BTreeMap<NaiveDate, Totals>,
    period: Period,
    first: NaiveDate,
    last: NaiveDate,
) -> Vec<(NaiveDate, Totals)> {
    let mut out = vec![];
    let mut s = period.start(first);
    while s <= last {
        let e = period.next(s);
        let mut t = Totals::default();
        for (_, d) in days.range(s..e) {
            t.add(d);
        }
        out.push((s, t));
        s = e;
    }
    out
}

/// Insight for the UI tip: what a kWh is worth used at home vs exported.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Insight {
    /// Share of exported kWh that fell in the highest-rate export window (null without exports
    /// or with a single export rate).
    pub peak_export_share_pct: Option<f64>,
    /// $ per kWh of solar used at home (avoided import ÷ solar-to-home; the tariff's mean
    /// import rate when there is no data).
    pub self_consumption_value_per_kwh: f64,
    /// $ actually earned per exported kWh (null without exports).
    pub export_value_per_kwh: Option<f64>,
    pub export_rate_min_per_kwh: Option<f64>,
    pub export_rate_max_per_kwh: Option<f64>,
}

pub fn insight(tariff: &Tariff, t: &Totals) -> Insight {
    let r4 = |v: f64| (v * 10000.0).round() / 10000.0;
    let peak = tariff.export_peak_rate();
    let range = tariff.export_rate_range();
    Insight {
        peak_export_share_pct: (t.export_kwh > 0.0 && peak.is_some())
            .then(|| (t.export_peak_kwh / t.export_kwh * 1000.0).round() / 10.0),
        self_consumption_value_per_kwh: r4(if t.solar_to_home_kwh > 0.0 {
            t.avoided_c / t.solar_to_home_kwh / 100.0
        } else {
            tariff.mean_import_rate() / 100.0
        }),
        export_value_per_kwh: (t.export_kwh > 0.0).then(|| r4(t.export_c / t.export_kwh / 100.0)),
        export_rate_min_per_kwh: range.map(|r| r4(r.0 / 100.0)),
        export_rate_max_per_kwh: range.map(|r| r4(r.1 / 100.0)),
    }
}

// ---------------------------------------------------------------------------------------------
// Forecast: per-15-minute-of-day profiles averaged over history days.

pub const SLOTS: usize = 96;

/// One local day's energy per 15-minute slot: [import, export, load, solar_to_home] kWh, and
/// whether the slot had data.
#[derive(Debug, Clone, PartialEq)]
pub struct DayProfile {
    pub slots: Vec<[f64; 4]>,
    pub present: Vec<bool>,
}

impl Default for DayProfile {
    fn default() -> Self {
        DayProfile {
            slots: vec![[0.0; 4]; SLOTS],
            present: vec![false; SLOTS],
        }
    }
}

impl DayProfile {
    pub fn add(&mut self, iv: &Interval) {
        let s = slot_of(iv.local);
        let v = &mut self.slots[s];
        v[0] += iv.import_kwh;
        v[1] += iv.export_kwh;
        v[2] += iv.load_kwh;
        v[3] += iv.solar_to_home_kwh;
        self.present[s] = true;
    }
    pub fn coverage(&self) -> usize {
        self.present.iter().filter(|p| **p).count()
    }
    /// Intervals for `date` from slot `from_slot` on; the first slot is scaled by `first_frac`
    /// and stamped at `first_at` (used for the rest of the current slot today).
    pub fn intervals(
        &self,
        date: NaiveDate,
        from_slot: usize,
        first_frac: f64,
        first_at: Option<NaiveDateTime>,
    ) -> Vec<Interval> {
        (from_slot..SLOTS)
            .map(|s| {
                let k = if s == from_slot { first_frac } else { 1.0 };
                let v = self.slots[s];
                let local = match (s == from_slot, first_at) {
                    (true, Some(t)) => t,
                    _ => date
                        .and_hms_opt((s / 4) as u32, (s % 4) as u32 * 15, 0)
                        .unwrap(),
                };
                Interval {
                    local,
                    import_kwh: v[0] * k,
                    export_kwh: v[1] * k,
                    load_kwh: v[2] * k,
                    solar_to_home_kwh: v[3] * k,
                }
            })
            .collect()
    }
}

pub fn slot_of(t: NaiveDateTime) -> usize {
    ((t.hour() * 60 + t.minute()) / 15) as usize
}

/// Mean profile across days, per slot over the days that have that slot.
pub fn mean_profile(days: &[&DayProfile]) -> DayProfile {
    let mut out = DayProfile::default();
    for s in 0..SLOTS {
        let have: Vec<&&DayProfile> = days.iter().filter(|d| d.present[s]).collect();
        if have.is_empty() {
            continue;
        }
        for k in 0..4 {
            out.slots[s][k] = have.iter().map(|d| d.slots[s][k]).sum::<f64>() / have.len() as f64;
        }
        out.present[s] = true;
    }
    out
}

/// Weighted sum of profiles; weights of missing (None) components are redistributed.
pub fn blend(parts: &[(f64, Option<&DayProfile>)]) -> Option<DayProfile> {
    let total: f64 = parts.iter().filter(|p| p.1.is_some()).map(|p| p.0).sum();
    if total <= 0.0 {
        return None;
    }
    let mut out = DayProfile::default();
    for (w, p) in parts {
        let Some(p) = p else { continue };
        let w = w / total;
        for s in 0..SLOTS {
            for k in 0..4 {
                out.slots[s][k] += w * p.slots[s][k];
            }
            out.present[s] |= p.present[s];
        }
    }
    Some(out)
}

/// Band across days: p10/p90 with ≥ 5 values, else min/max. None when empty.
pub fn band(values: &[f64]) -> Option<(f64, f64)> {
    if values.is_empty() {
        return None;
    }
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    if v.len() < 5 {
        return Some((v[0], v[v.len() - 1]));
    }
    Some((percentile(&v, 0.1), percentile(&v, 0.9)))
}

/// Linear-interpolated percentile of sorted values.
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    let pos = p * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }
    fn iv(t: &str, imp: f64, exp: f64, load: f64, s2h: f64) -> Interval {
        Interval {
            local: dt(t),
            import_kwh: imp,
            export_kwh: exp,
            load_kwh: load,
            solar_to_home_kwh: s2h,
        }
    }
    fn tou() -> Tariff {
        let p = |n: &str, c, days: Vec<u8>, s: &str, e: &str| ImportPeriod {
            name: n.into(),
            c_per_kwh: c,
            days,
            start: s.into(),
            end: e.into(),
        };
        Tariff {
            plan_name: "TOU".into(),
            import_periods: vec![
                p("Weekday peak", 50.0, vec![0, 1, 2, 3, 4], "15:00", "21:00"),
                p("Night", 10.0, all_days(), "22:00", "06:00"),
                p("Other", 30.0, all_days(), "00:00", "24:00"),
            ],
            ..default_tariff()
        }
    }

    #[test]
    fn hhmm_parsing() {
        assert_eq!(parse_hhmm("07:30", false), Some(450));
        assert_eq!(parse_hhmm("7:05", false), Some(425));
        assert_eq!(parse_hhmm("24:00", false), None);
        assert_eq!(parse_hhmm("24:00", true), Some(1440));
        assert_eq!(parse_hhmm("24:01", true), None);
        assert_eq!(parse_hhmm("12:60", true), None);
        assert_eq!(parse_hhmm("1230", true), None);
    }

    #[test]
    fn period_matching_wrap_and_weekdays() {
        let t = tou();
        // 2026-12-07 is a Monday.
        assert_eq!(t.import_rate(dt("2026-12-07 15:00")), 50.0);
        assert_eq!(t.import_rate(dt("2026-12-07 20:59")), 50.0);
        assert_eq!(t.import_rate(dt("2026-12-07 21:00")), 30.0);
        assert_eq!(t.import_rate(dt("2026-12-07 14:59")), 30.0);
        // Saturday: no weekday peak.
        assert_eq!(t.import_rate(dt("2026-12-12 16:00")), 30.0);
        // Night wraps midnight.
        assert_eq!(t.import_rate(dt("2026-12-07 23:30")), 10.0);
        assert_eq!(t.import_rate(dt("2026-12-08 00:00")), 10.0);
        assert_eq!(t.import_rate(dt("2026-12-08 05:59")), 10.0);
        assert_eq!(t.import_rate(dt("2026-12-08 06:00")), 30.0);
        // DEBS export windows, wrapping off-peak.
        let d = default_tariff();
        assert_eq!(d.export_rate(dt("2026-12-07 15:00")), 10.0);
        assert_eq!(d.export_rate(dt("2026-12-07 21:00")), 2.0);
        assert_eq!(d.export_rate(dt("2026-12-07 03:00")), 2.0);
        assert_eq!(d.export_rate(dt("2026-12-07 14:45")), 2.0);
        assert_eq!(d.import_rate(dt("2026-12-13 03:00")), 33.26);
        assert_eq!(d.export_rate_range(), Some((2.0, 10.0)));
    }

    #[test]
    fn midday_saver_windows_and_ev_overlay() {
        let m = midday_saver();
        let mut v = m.clone();
        assert!(v.validate().is_ok());
        let mut v = ev_add_on();
        assert!(v.validate().is_ok());
        for (t, c) in [
            ("2026-12-12 08:59", 24.34),
            ("2026-12-12 09:00", 8.85),
            ("2026-12-12 14:59", 8.85),
            ("2026-12-12 15:00", 55.33),
            ("2026-12-12 20:59", 55.33),
            ("2026-12-12 21:00", 24.34),
            ("2026-12-12 23:00", 24.34),
            ("2026-12-13 03:00", 24.34),
        ] {
            assert_eq!(m.import_rate(dt(t)), c, "{t}");
        }
        let e = ev_add_on();
        for (t, c) in [
            ("2026-12-12 22:59", 24.34),
            ("2026-12-12 23:00", 19.92),
            ("2026-12-13 05:59", 19.92),
            ("2026-12-13 06:00", 24.34),
            ("2026-12-13 09:00", 8.85),
            ("2026-12-13 15:00", 55.33),
        ] {
            assert_eq!(e.import_rate(dt(t)), c, "{t}");
        }
        assert_eq!(e.export_rate(dt("2026-12-13 15:00")), 10.0);
        assert_eq!(e.export_daily_cap_kwh, Some(50.0));
    }

    #[test]
    fn validation() {
        let mut t = default_tariff();
        assert!(t.validate().is_ok());
        let mut t = tou();
        assert!(t.validate().is_ok());
        assert_eq!(t.import_periods[2].end, "24:00");

        // Gap: weekday peak only, others removed → gaps reported per day.
        let mut g = tou();
        g.import_periods.truncate(2);
        let e = g.validate().unwrap_err();
        assert!(e.contains("Mon 06:00–15:00"), "{e}");
        assert!(e.contains("Sat 06:00–22:00") || e.contains("more"), "{e}");
        let mut g = tou();
        g.import_periods[2].days = vec![0, 1, 2, 3, 4, 5];
        let e = g.validate().unwrap_err();
        assert!(e.contains("Sun 06:00–22:00"), "{e}");

        let mut b = default_tariff();
        b.import_periods[0].start = "25:00".into();
        assert!(b.validate().is_err());
        let mut b = default_tariff();
        b.import_periods[0].c_per_kwh = -1.0;
        assert!(b.validate().is_err());
        let mut b = default_tariff();
        b.import_periods[0].days = vec![7];
        assert!(b.validate().is_err());
        let mut b = default_tariff();
        b.export_daily_cap_kwh = Some(-1.0);
        assert!(b.validate().is_err());
        let mut b = default_tariff();
        b.effective_from = "July".into();
        assert!(b.validate().is_err());
        let mut b = default_tariff();
        b.import_periods.clear();
        assert!(b.validate().is_err());
    }

    #[test]
    fn export_cap_in_time_order() {
        let mut t = default_tariff();
        t.export_daily_cap_kwh = Some(5.0);
        // 4 kWh at 2c at 10:00, 4 kWh at 10c at 16:00 (given out of order): only 1 kWh of the
        // later one is credited.
        let ivs = [
            iv("2026-12-07 16:00", 0.0, 4.0, 0.0, 0.0),
            iv("2026-12-07 10:00", 0.0, 4.0, 0.0, 0.0),
            // The next day the cap resets.
            iv("2026-12-08 16:00", 0.0, 4.0, 0.0, 0.0),
        ];
        let days = price_days(&t, &ivs);
        let d1 = days[&NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()];
        assert!((d1.export_c - (4.0 * 2.0 + 1.0 * 10.0)).abs() < 1e-9);
        assert_eq!(d1.export_kwh, 8.0);
        assert_eq!(d1.export_peak_kwh, 4.0);
        assert_eq!(d1.export_offpeak_kwh, 4.0);
        let d2 = days[&NaiveDate::from_ymd_opt(2026, 12, 8).unwrap()];
        assert!((d2.export_c - 40.0).abs() < 1e-9);
        // No cap.
        t.export_daily_cap_kwh = None;
        let d1 = price_days(&t, &ivs)[&NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()];
        assert!((d1.export_c - 48.0).abs() < 1e-9);
    }

    #[test]
    fn cost_and_savings_math() {
        // One day: load 1 kW all day; solar 3 kW 09:00–17:00 (hourly intervals).
        let t = default_tariff();
        let mut ivs = vec![];
        for h in 0..24 {
            let p = Powers {
                load_w: Some(1000.0),
                ac_w: Some(if (9..17).contains(&h) { 3000.0 } else { 0.0 }),
                import_w: Some(if (9..17).contains(&h) { 0.0 } else { 1000.0 }),
                export_w: Some(if (9..17).contains(&h) { 2000.0 } else { 0.0 }),
            };
            ivs.push(p.interval(dt(&format!("2026-12-07 {h:02}:00")), 1.0));
        }
        let days = price_days(&t, &ivs);
        assert_eq!(days.len(), 1);
        let d = days.values().next().unwrap();
        let r = d.row();
        assert_eq!(r.import_kwh, 16.0);
        assert_eq!(r.export_kwh, 16.0);
        assert_eq!(r.load_kwh, 24.0);
        assert_eq!(r.solar_to_home_kwh, 8.0);
        assert_eq!(r.import_cost, 5.32); // 16 × 33.26 = 532.16c
        assert_eq!(r.supply_cost, 1.19);
        assert_eq!(r.export_credit, 0.64); // 4 kWh × 10c + 12 kWh × 2c
        assert_eq!(r.net_cost, 5.87); // 532.16 + 119.24 − 64
        assert_eq!(r.without_solar_cost, 9.17); // 798.24 + 119.24
        assert_eq!(r.savings, 3.30);
        assert_eq!(r.avoided_import, 2.66);
        assert_eq!(r.export_peak_kwh, 4.0);
        assert_eq!(r.export_offpeak_kwh, 12.0);
        assert_eq!(r.days, 1);
        let ins = insight(&t, d);
        assert_eq!(ins.peak_export_share_pct, Some(25.0));
        assert_eq!(ins.self_consumption_value_per_kwh, 0.3326);
        assert_eq!(ins.export_value_per_kwh, Some(0.04));
    }

    #[test]
    fn powers_fallbacks() {
        let at = dt("2026-12-07 12:00");
        let i = Powers {
            import_w: Some(0.0),
            export_w: Some(500.0),
            load_w: None,
            ac_w: Some(2000.0),
        }
        .interval(at, 0.25);
        assert!((i.load_kwh - 0.375).abs() < 1e-12);
        assert!((i.solar_to_home_kwh - 0.375).abs() < 1e-12);
        let i = Powers {
            import_w: Some(400.0),
            export_w: None,
            load_w: Some(1000.0),
            ac_w: None,
        }
        .interval(at, 1.0);
        assert!((i.solar_to_home_kwh - 0.6).abs() < 1e-12);
    }

    #[test]
    fn periods_and_rollup() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(); // Thursday
        assert_eq!(Period::Week.start(d).to_string(), "2026-12-07");
        assert_eq!(
            Period::Month.next(Period::Month.start(d)).to_string(),
            "2027-01-01"
        );
        assert_eq!(
            Period::Day.default_from(d).unwrap().to_string(),
            "2026-11-10"
        );
        assert_eq!(
            Period::Month.default_from(d).unwrap().to_string(),
            "2026-01-01"
        );
        assert_eq!(
            Period::Week.default_from(d).unwrap().to_string(),
            "2026-09-21"
        );
        let mut days = BTreeMap::new();
        let one = Totals {
            import_c: 100.0,
            supply_c: 50.0,
            days: 1,
            ..Default::default()
        };
        days.insert(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(), one);
        days.insert(d, one);
        let rows = roll_up(&days, Period::Month, d - Duration::days(20), d);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1.days, 1);
        assert_eq!(rows[1].1.net_c(), 150.0);
        let rows = roll_up(&days, Period::Week, d - Duration::days(4), d);
        assert_eq!(rows.len(), 2); // weeks of Nov 30 and Dec 7
    }

    #[test]
    fn forecast_averaging() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let mut a = DayProfile::default();
        let mut b = DayProfile::default();
        a.add(&iv("2026-12-07 10:00", 1.0, 0.0, 2.0, 1.0));
        a.add(&iv("2026-12-07 10:05", 1.0, 0.0, 2.0, 1.0)); // same slot, summed
        b.add(&iv("2026-12-07 10:10", 4.0, 0.0, 4.0, 0.0));
        b.add(&iv("2026-12-07 23:50", 1.0, 0.0, 1.0, 0.0)); // only in b
        let m = mean_profile(&[&a, &b]);
        assert_eq!(m.slots[40], [3.0, 0.0, 4.0, 1.0]);
        assert_eq!(m.slots[95], [1.0, 0.0, 1.0, 0.0]);
        assert_eq!(m.coverage(), 2);
        let bl = blend(&[(0.5, Some(&a)), (0.3, None), (0.2, Some(&b))]).unwrap();
        // weights renormalised to 5/7 and 2/7
        assert!((bl.slots[40][0] - (2.0 * 5.0 / 7.0 + 4.0 * 2.0 / 7.0)).abs() < 1e-12);
        assert!(blend(&[(1.0, None)]).is_none());
        // Remainder of the day from 10:07 (slot 40 is 7/15 elapsed).
        let rest = m.intervals(date, 40, 8.0 / 15.0, Some(dt("2026-12-07 10:07")));
        assert_eq!(rest.len(), 56);
        assert!((rest[0].import_kwh - 1.6).abs() < 1e-12);
        assert_eq!(rest[1].local, dt("2026-12-07 10:15"));

        assert_eq!(band(&[]), None);
        assert_eq!(band(&[3.0, 1.0, 2.0]), Some((1.0, 3.0)));
        let v: Vec<f64> = (0..11).map(|i| i as f64).collect();
        assert_eq!(band(&v), Some((1.0, 9.0)));
    }
}
