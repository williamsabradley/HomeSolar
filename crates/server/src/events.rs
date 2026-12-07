//! Unit 10: event detector. Watches `tag_latest` and the collector status every few seconds and
//! writes `events` rows on transitions: inverter status changes, faults, derating, collector
//! disconnects / stale data, over-temperature, grid voltage/frequency excursions, PV over-voltage,
//! user-defined threshold rules (settings key `event_rules`) and a daily summary after local
//! midnight.
//!
//! Ongoing conditions are events with a `cond` key that stay active (`cleared_at IS NULL`) until
//! the condition ends; one-off events (status changes, daily summary) are written already cleared
//! (`cleared_at = ts`). Each condition has a raise delay and a clear delay: it must be true
//! continuously for `set_s` before the event is raised and false continuously for `clear_s` before
//! it is cleared, so a value hovering at a threshold does not flap. Readings older than
//! `stale_s` count as unknown and neither raise nor clear anything.
//!
//! The detector's memory (active conditions) is rebuilt from the active events in the database on
//! start, so a restart neither duplicates nor forgets them. The last seen inverter status and the
//! last summarised day are kept in settings key `event_detector`.
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::AppState;

/// User threshold rules: `Rule[]`.
pub const RULES_KEY: &str = "event_rules";
/// Detector thresholds: `EventConfig`.
pub const CONFIG_KEY: &str = "event_config";
/// Detector memory: `{last_status, summary_date}`.
pub const STATE_KEY: &str = "event_detector";
/// How often the background job runs a detector step.
pub const TICK: std::time::Duration = std::time::Duration::from_secs(5);

// ---------------------------------------------------------------------------------------------
// Decoding (Growatt Modbus RTU protocol, TL-X / TL-XH / MOD-XH input registers)
// ---------------------------------------------------------------------------------------------

/// Inverter run state, input register 0 (`inverter_status`). Mapping used here:
///
/// | code | meaning |
/// |---|---|
/// | 0 | Waiting (standby; no or too little PV, e.g. at night) |
/// | 1 | Normal (generating) |
/// | 2 | Checking (reserved in the TL-XH table) |
/// | 3 | Fault |
/// | 4 | Flash (firmware upgrade) |
/// | 5 | Normal, PV + battery online (TL-XH "PV-Bat online") |
/// | 6 | Normal, battery online (TL-XH "Bat online") |
/// | 7 | Off-grid (EPS) from PV |
/// | 8 | Off-grid (EPS) from battery |
///
/// The MOD TL3-XH without a battery reports 0 at night and 1 (some firmware: 5) while
/// generating. Unknown codes decode as "Status N".
pub fn status_text(code: i64) -> String {
    match code {
        0 => "Waiting".into(),
        1 => "Normal".into(),
        2 => "Checking".into(),
        3 => "Fault".into(),
        4 => "Flash (firmware upgrade)".into(),
        5 => "Normal (PV + battery online)".into(),
        6 => "Normal (battery online)".into(),
        7 => "Off-grid (PV)".into(),
        8 => "Off-grid (battery)".into(),
        n => format!("Status {n}"),
    }
}

/// Status code meaning "the inverter is in a fault state".
pub const STATUS_FAULT: i64 = 3;

/// Fault code, input register 105 (`fault_code`, 0 = none). Two numbering schemes exist:
/// older firmware reports 1–32 (protocol table: 1–23 = "Error 99+x", 24–32 named below); newer
/// TL-X/TL-XH/MOD firmware reports the display code (200–4xx). Only codes we are reasonably sure
/// of are named (best effort, check the inverter manual); anything else is "fault code N".
pub fn fault_text(code: i64) -> String {
    let name = match code {
        1..=23 => return format!("Error {} (fault code {code})", 99 + code),
        24 => "Auto test failed",
        25 => "No AC connection (grid lost)",
        26 => "PV isolation low",
        27 => "Residual (leakage) current high",
        28 => "Output DC current high",
        29 => "PV voltage high",
        30 => "AC voltage out of range",
        31 => "AC frequency out of range",
        32 => "Module over-temperature",
        200 => "AFCI fault (arc detected)",
        201 => "Residual (leakage) current high",
        202 => "PV voltage high",
        203 => "PV isolation low",
        300 => "AC voltage out of range",
        302 => "No AC connection (grid lost)",
        303 => "PE / neutral abnormal",
        304 => "AC frequency out of range",
        405 => "Relay fault",
        407 => "Auto test failed",
        408 => "Over-temperature",
        409 => "Bus voltage abnormal",
        411 => "Internal communication fault",
        414 => "EEPROM fault",
        _ => return format!("fault code {code}"),
    };
    format!("{name} (fault code {code})")
}

/// Derating reason, input register 104 (`derating_mode`, 0 = none), per the TL-X/TL-XH protocol.
pub fn derating_text(code: i64) -> String {
    let name = match code {
        0 => "None",
        1 => "PV (high PV voltage/power)",
        2 => "Constant power",
        3 => "Grid voltage high",
        4 => "Grid frequency high",
        5 => "DC source mode",
        6 => "Inverter temperature",
        7 => "Active power command (power limit)",
        8 => "Load ramp (soft start)",
        9 => "Overload, timed",
        10 => "Internal temperature",
        11 => "Ambient temperature",
        12 => "Line impedance",
        13 => "Parallel anti-backflow (export limit)",
        14 => "Export limit (anti-backflow)",
        15 => "Battery converter load priority",
        16 => "CT check error",
        _ => return format!("derating mode {code}"),
    };
    name.to_string()
}

/// Derating that is part of normal operation (export limit, ramp, commanded limit) is `info`;
/// thermal/grid/PV/fault-related derating is a `warning`.
pub fn derating_severity(code: i64) -> Severity {
    match code {
        7 | 8 | 13 | 14 | 15 => Severity::Info,
        _ => Severity::Warning,
    }
}

// ---------------------------------------------------------------------------------------------
// Model, configuration and rules
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Fault,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Fault => "fault",
        }
    }

    pub fn parse(s: &str) -> Option<Severity> {
        match s {
            "info" => Some(Severity::Info),
            "warning" => Some(Severity::Warning),
            "fault" => Some(Severity::Fault),
            _ => None,
        }
    }
}

/// An `events` row as returned by the API.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Event {
    pub id: i64,
    pub ts: DateTime<Utc>,
    pub severity: String,
    pub kind: String,
    pub source: String,
    pub code: Option<i32>,
    pub tag: Option<String>,
    pub message: String,
    pub value: Option<f64>,
    pub data: Value,
    pub cleared_at: Option<DateTime<Utc>>,
    pub acknowledged_at: Option<DateTime<Utc>>,
    pub acknowledged_by: Option<String>,
    pub active: bool,
}

/// Column list for `Event` (append to `SELECT` / `RETURNING`).
pub const EVENT_COLS: &str = "id, ts, severity, kind, source, code, tag, message, value, data, \
     cleared_at, acknowledged_at, acknowledged_by, (cleared_at IS NULL) AS active";

/// An event to be written.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub severity: Severity,
    pub kind: String,
    pub source: String,
    pub tag: Option<String>,
    pub code: Option<i64>,
    pub message: String,
    pub value: Option<f64>,
    pub data: Value,
}

impl NewEvent {
    fn new(severity: Severity, kind: &str, source: &str, message: String) -> Self {
        Self {
            severity,
            kind: kind.into(),
            source: source.into(),
            tag: None,
            code: None,
            message,
            value: None,
            data: json!({}),
        }
    }

    fn tag(mut self, tag: &str, value: Option<f64>) -> Self {
        self.tag = Some(tag.into());
        self.value = value;
        self
    }

    fn code(mut self, code: i64) -> Self {
        self.code = Some(code);
        self
    }
}

/// Detector thresholds (settings key `event_config`). Missing fields take the defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventConfig {
    /// `inverter_temp` at or above this (°C) for `temp_for_s` raises a warning.
    pub temp_warn_c: f64,
    pub temp_for_s: f64,
    /// Grid phase voltage limits (V), AS/NZS 4777.2 sustained limits by default.
    pub grid_v_min: f64,
    pub grid_v_max: f64,
    /// Grid frequency limits (Hz).
    pub grid_f_min: f64,
    pub grid_f_max: f64,
    /// Grid voltage/frequency excursions must last this long to raise (and to clear).
    pub grid_for_s: f64,
    /// PV string voltage (pv1/pv2) above this (V) raises a warning (MOD TL3-XH max is 1100 V).
    pub pv_v_max: f64,
    /// No poll / no new data for this long is "stale"; older readings count as unknown.
    pub stale_s: f64,
    /// The collector must report disconnected for this long before an event is raised.
    pub disconnect_for_s: f64,
    /// Write a daily summary info event after local midnight.
    pub daily_summary: bool,
}

impl Default for EventConfig {
    fn default() -> Self {
        Self {
            temp_warn_c: 70.0,
            temp_for_s: 30.0,
            grid_v_min: 216.0,
            grid_v_max: 253.0,
            grid_f_min: 49.5,
            grid_f_max: 50.5,
            grid_for_s: 30.0,
            pv_v_max: 1000.0,
            stale_s: 60.0,
            disconnect_for_s: 10.0,
            daily_summary: true,
        }
    }
}

/// Longest raise/clear delay accepted (1 day).
pub const MAX_FOR_S: f64 = 86_400.0;

impl EventConfig {
    pub fn validate(&self) -> Result<(), String> {
        let nums = [
            ("temp_warn_c", self.temp_warn_c),
            ("temp_for_s", self.temp_for_s),
            ("grid_v_min", self.grid_v_min),
            ("grid_v_max", self.grid_v_max),
            ("grid_f_min", self.grid_f_min),
            ("grid_f_max", self.grid_f_max),
            ("grid_for_s", self.grid_for_s),
            ("pv_v_max", self.pv_v_max),
            ("stale_s", self.stale_s),
            ("disconnect_for_s", self.disconnect_for_s),
        ];
        for (k, v) in nums {
            if !v.is_finite() || v < 0.0 {
                return Err(format!("{k} must be a number ≥ 0"));
            }
        }
        for (k, v) in [
            ("temp_for_s", self.temp_for_s),
            ("grid_for_s", self.grid_for_s),
            ("disconnect_for_s", self.disconnect_for_s),
            ("stale_s", self.stale_s),
        ] {
            if v > MAX_FOR_S {
                return Err(format!("{k} must be ≤ {MAX_FOR_S}"));
            }
        }
        if self.grid_v_min >= self.grid_v_max {
            return Err("grid_v_min must be below grid_v_max".into());
        }
        if self.grid_f_min >= self.grid_f_max {
            return Err("grid_f_min must be below grid_f_max".into());
        }
        if self.stale_s < 10.0 {
            return Err("stale_s must be at least 10".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    #[serde(rename = ">")]
    Gt,
    #[serde(rename = "<")]
    Lt,
    #[serde(rename = ">=")]
    Ge,
    #[serde(rename = "<=")]
    Le,
    #[serde(rename = "==")]
    Eq,
}

impl Op {
    pub fn eval(self, a: f64, b: f64) -> bool {
        match self {
            Op::Gt => a > b,
            Op::Lt => a < b,
            Op::Ge => a >= b,
            Op::Le => a <= b,
            Op::Eq => a == b,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Op::Gt => ">",
            Op::Lt => "<",
            Op::Ge => ">=",
            Op::Le => "<=",
            Op::Eq => "==",
        }
    }
}

fn default_severity() -> Severity {
    Severity::Warning
}

fn yes() -> bool {
    true
}

/// A user threshold rule: raise `severity` when `tag op value` holds for `for_s` seconds; clear
/// when it has not held for `for_s` seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// Stable id (assigned on save when empty).
    #[serde(default)]
    pub id: String,
    /// Tag key.
    pub tag: String,
    pub op: Op,
    pub value: f64,
    #[serde(default)]
    pub for_s: f64,
    #[serde(default = "default_severity")]
    pub severity: Severity,
    /// Event message; `{value}`, `{tag}` and `{threshold}` are substituted. Empty = generated.
    #[serde(default)]
    pub message: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

pub const MAX_RULES: usize = 100;

/// Validate rules and assign ids to new ones. `tags` = known tag keys.
pub fn validate_rules(mut rules: Vec<Rule>, tags: &HashSet<String>) -> Result<Vec<Rule>, String> {
    if rules.len() > MAX_RULES {
        return Err(format!("at most {MAX_RULES} rules"));
    }
    let mut ids = HashSet::new();
    for (i, r) in rules.iter_mut().enumerate() {
        let n = i + 1;
        r.tag = r.tag.trim().to_string();
        r.message = r.message.trim().to_string();
        r.id = r.id.trim().to_string();
        if !tags.contains(&r.tag) {
            return Err(format!("rule {n}: unknown tag {:?}", r.tag));
        }
        if !r.value.is_finite() {
            return Err(format!("rule {n}: value must be a number"));
        }
        if !r.for_s.is_finite() || r.for_s < 0.0 || r.for_s > MAX_FOR_S {
            return Err(format!("rule {n}: for_s must be between 0 and {MAX_FOR_S}"));
        }
        if r.message.chars().count() > 200 {
            return Err(format!("rule {n}: message longer than 200 characters"));
        }
        if !r.id.is_empty() {
            let ok = r.id.len() <= 40
                && r.id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !ok {
                return Err(format!(
                    "rule {n}: id must be ≤ 40 letters, digits, '_' or '-'"
                ));
            }
            if !ids.insert(r.id.clone()) {
                return Err(format!("rule {n}: duplicate id {:?}", r.id));
            }
        }
    }
    // New rules get a random id (`r` + 8 hex digits), so a deleted rule's id (and its active
    // event) is never inherited by a new rule.
    for r in rules.iter_mut().filter(|r| r.id.is_empty()) {
        let id = loop {
            let id = format!("r{:08x}", rand::random::<u32>());
            if !ids.contains(&id) {
                break id;
            }
        };
        r.id = id;
        ids.insert(r.id.clone());
    }
    Ok(rules)
}

/// Identity of a rule's definition (FNV-1a over tag, op, threshold, severity and message), so
/// editing a rule replaces its active event. Stable across restarts (stored in the event's
/// `data.ident`).
pub fn rule_ident(r: &Rule) -> i64 {
    let def = format!(
        "{}|{}|{}|{}|{}",
        r.tag,
        r.op.as_str(),
        r.value.to_bits(),
        r.severity.as_str(),
        r.message
    );
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in def.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h as i64
}

fn fmt_num(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r == r.trunc() {
        format!("{r:.0}")
    } else {
        format!("{r}")
    }
}

/// The event message for a rule firing with `value`.
pub fn rule_message(r: &Rule, name: &str, unit: &str, value: f64) -> String {
    let unit = if unit.is_empty() {
        String::new()
    } else {
        format!(" {unit}")
    };
    if r.message.is_empty() {
        return format!(
            "{name} {} {}{unit} (now {}{unit})",
            r.op.as_str(),
            fmt_num(r.value),
            fmt_num(value)
        );
    }
    r.message
        .replace("{value}", &fmt_num(value))
        .replace("{threshold}", &fmt_num(r.value))
        .replace("{tag}", name)
}

// ---------------------------------------------------------------------------------------------
// Pure evaluation
// ---------------------------------------------------------------------------------------------

/// Latest reading of a tag.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub ts: DateTime<Utc>,
    pub value: f64,
    pub name: String,
    pub unit: String,
}

/// The collector's last status report.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectorInfo {
    /// When the collector last wrote its status (after every poll attempt).
    pub updated_at: DateTime<Utc>,
    pub connected: bool,
    pub last_error: Option<String>,
}

/// Everything one detector step looks at.
#[derive(Debug, Clone)]
pub struct Inputs {
    pub now: DateTime<Utc>,
    /// Tag key → latest reading.
    pub values: HashMap<String, Reading>,
    /// Newest `tag_latest.ts` over all tags.
    pub newest: Option<DateTime<Utc>>,
    pub collector: Option<CollectorInfo>,
}

fn secs(d: Duration) -> f64 {
    d.num_milliseconds() as f64 / 1000.0
}

impl Inputs {
    /// The tag's value if it is recent enough to act on.
    pub fn fresh(&self, key: &str, stale_s: f64) -> Option<f64> {
        let r = self.values.get(key)?;
        (secs(self.now - r.ts) <= stale_s).then_some(r.value)
    }

    fn name(&self, key: &str) -> String {
        self.values
            .get(key)
            .map(|r| r.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| key.to_string())
    }
}

/// One condition as seen in this step.
#[derive(Debug, Clone, PartialEq)]
pub struct Obs {
    /// Condition key (unique among active events).
    pub cond: String,
    /// Some(true/false) = condition holds / does not; None = unknown (stale or missing data).
    pub active: Option<bool>,
    /// Identity of the condition's current state (fault code, derating mode, rule definition).
    /// An active event whose ident differs is cleared and replaced at once; None = unknown or
    /// not applicable (never replaces).
    pub ident: Option<i64>,
    /// Seconds the condition must hold before raising / be absent before clearing.
    pub set_s: f64,
    pub clear_s: f64,
    /// The event to write when raised (message reflects the current reading).
    pub event: NewEvent,
}

/// Evaluate every condition (built-in checks and enabled rules) against the inputs.
pub fn evaluate(inp: &Inputs, cfg: &EventConfig, rules: &[Rule]) -> Vec<Obs> {
    let stale = cfg.stale_s;
    let mut out = Vec::new();

    // Fault: a non-zero fault code, or status = fault.
    let status = inp.fresh("inverter_status", stale).map(|v| v as i64);
    let fault = inp.fresh("fault_code", stale).map(|v| v as i64);
    {
        let active = match (status, fault) {
            (None, None) => None,
            _ => Some(fault.is_some_and(|c| c != 0) || status == Some(STATUS_FAULT)),
        };
        let code = fault.unwrap_or(0);
        let message = if code != 0 {
            format!("Inverter fault: {}", fault_text(code))
        } else {
            "Inverter in fault state".to_string()
        };
        out.push(Obs {
            cond: "fault".into(),
            active,
            // Unknown code (stale/missing register) = "unchanged", so a fault is not replaced
            // just because one read of fault_code failed.
            ident: fault,
            set_s: 0.0,
            clear_s: 0.0,
            event: NewEvent::new(Severity::Fault, "fault", "fault", message)
                .tag("fault_code", fault.map(|c| c as f64))
                .code(code),
        });
    }

    // Derating.
    {
        let mode = inp.fresh("derating_mode", stale).map(|v| v as i64);
        let m = mode.unwrap_or(0);
        out.push(Obs {
            cond: "derating".into(),
            active: mode.map(|m| m != 0),
            ident: Some(m),
            set_s: 0.0,
            clear_s: 0.0,
            event: NewEvent::new(
                derating_severity(m),
                "derating",
                "derating",
                format!("Inverter derating: {}", derating_text(m)),
            )
            .tag("derating_mode", mode.map(|m| m as f64))
            .code(m),
        });
    }

    // Over-temperature.
    {
        let t = inp.fresh("inverter_temp", stale);
        out.push(Obs {
            cond: "over_temperature".into(),
            active: t.map(|t| t >= cfg.temp_warn_c),
            ident: None,
            set_s: cfg.temp_for_s,
            clear_s: cfg.temp_for_s,
            event: NewEvent::new(
                Severity::Warning,
                "over_temperature",
                "temperature",
                format!(
                    "Inverter temperature {} °C (≥ {} °C)",
                    fmt_num(t.unwrap_or(0.0)),
                    fmt_num(cfg.temp_warn_c)
                ),
            )
            .tag("inverter_temp", t),
        });
    }

    // Grid voltage per phase. Readings below 50 V mean "not measured" (inverter in standby).
    for key in ["l1_voltage", "l2_voltage", "l3_voltage"] {
        let v = inp.fresh(key, stale);
        let measured = v.filter(|v| *v >= 50.0);
        out.push(Obs {
            cond: format!("grid_voltage:{key}"),
            active: measured.map(|v| v < cfg.grid_v_min || v > cfg.grid_v_max),
            ident: None,
            set_s: cfg.grid_for_s,
            clear_s: cfg.grid_for_s,
            event: NewEvent::new(
                Severity::Warning,
                "grid_voltage",
                "grid",
                format!(
                    "{} {} V outside {}–{} V",
                    inp.name(key),
                    fmt_num(v.unwrap_or(0.0)),
                    fmt_num(cfg.grid_v_min),
                    fmt_num(cfg.grid_v_max)
                ),
            )
            .tag(key, v),
        });
    }

    // Grid frequency (readings below 40 Hz = not measured).
    {
        let f = inp.fresh("grid_frequency", stale);
        out.push(Obs {
            cond: "grid_frequency".into(),
            active: f
                .filter(|f| *f >= 40.0)
                .map(|f| f < cfg.grid_f_min || f > cfg.grid_f_max),
            ident: None,
            set_s: cfg.grid_for_s,
            clear_s: cfg.grid_for_s,
            event: NewEvent::new(
                Severity::Warning,
                "grid_frequency",
                "grid",
                format!(
                    "Grid frequency {} Hz outside {}–{} Hz",
                    fmt_num(f.unwrap_or(0.0)),
                    fmt_num(cfg.grid_f_min),
                    fmt_num(cfg.grid_f_max)
                ),
            )
            .tag("grid_frequency", f),
        });
    }

    // PV string over-voltage.
    for key in ["pv1_voltage", "pv2_voltage"] {
        let v = inp.fresh(key, stale);
        out.push(Obs {
            cond: format!("pv_voltage:{key}"),
            active: v.map(|v| v > cfg.pv_v_max),
            ident: None,
            set_s: 10.0,
            clear_s: 10.0,
            event: NewEvent::new(
                Severity::Warning,
                "pv_voltage",
                "pv",
                format!(
                    "{} {} V above {} V",
                    inp.name(key),
                    fmt_num(v.unwrap_or(0.0)),
                    fmt_num(cfg.pv_v_max)
                ),
            )
            .tag(key, v),
        });
    }

    // Collector: disconnected (reported by a running collector) and stale data (no status
    // update, or connected but no new values, for longer than stale_s).
    {
        let (disc, stale_obs) = match &inp.collector {
            None => ((None, String::new()), (None, String::new(), None::<f64>)),
            Some(c) => {
                let status_age = secs(inp.now - c.updated_at);
                let data_age = inp.newest.map(|t| secs(inp.now - t)).unwrap_or(status_age);
                let status_stale = status_age > stale;
                let disc = if status_stale {
                    (None, String::new())
                } else {
                    let err = c
                        .last_error
                        .as_deref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default();
                    (
                        Some(!c.connected),
                        format!("Collector disconnected from the inverter{err}"),
                    )
                };
                let st = if status_stale {
                    (
                        Some(true),
                        format!(
                            "Collector not running: no status update for {} s",
                            status_age.round()
                        ),
                        Some(status_age.round()),
                    )
                } else if c.connected && data_age > stale {
                    (
                        Some(true),
                        format!("No new data for {} s", data_age.round()),
                        Some(data_age.round()),
                    )
                } else {
                    (Some(false), String::new(), None)
                };
                (disc, st)
            }
        };
        out.push(Obs {
            cond: "collector_disconnected".into(),
            active: disc.0,
            ident: None,
            set_s: cfg.disconnect_for_s,
            clear_s: 0.0,
            event: NewEvent::new(
                Severity::Warning,
                "collector_disconnected",
                "collector",
                disc.1,
            ),
        });
        let mut ev = NewEvent::new(Severity::Warning, "stale_data", "collector", stale_obs.1);
        ev.value = stale_obs.2;
        out.push(Obs {
            cond: "stale_data".into(),
            active: stale_obs.0,
            ident: None,
            set_s: 0.0,
            clear_s: 0.0,
            event: ev,
        });
    }

    // User rules.
    for r in rules.iter().filter(|r| r.enabled) {
        let v = inp.fresh(&r.tag, stale);
        let (name, unit) = inp
            .values
            .get(&r.tag)
            .map(|x| (inp.name(&r.tag), x.unit.clone()))
            .unwrap_or_else(|| (r.tag.clone(), String::new()));
        let mut ev = NewEvent::new(
            r.severity,
            "rule",
            "rule",
            rule_message(r, &name, &unit, v.unwrap_or(0.0)),
        )
        .tag(&r.tag, v);
        ev.data = json!({ "rule": r });
        out.push(Obs {
            cond: format!("rule:{}", r.id),
            active: v.map(|v| r.op.eval(v, r.value)),
            ident: Some(rule_ident(r)),
            set_s: r.for_s,
            clear_s: r.for_s,
            event: ev,
        });
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Hysteresis
// ---------------------------------------------------------------------------------------------

/// What to do with a condition's event after an observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Hold,
    Raise,
    Clear,
    /// Clear the active event and raise a new one (the condition's ident changed).
    Replace,
}

/// Per-condition detector memory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    /// The active event, if raised.
    pub event_id: Option<i64>,
    /// The active event's ident.
    pub ident: Option<i64>,
    true_since: Option<DateTime<Utc>>,
    false_since: Option<DateTime<Utc>>,
}

impl Track {
    /// Memory for an event that is already active (loaded from the DB).
    pub fn active(event_id: i64, ident: Option<i64>, since: DateTime<Utc>) -> Self {
        Self {
            event_id: Some(event_id),
            ident,
            true_since: Some(since),
            false_since: None,
        }
    }

    /// Feed one observation: raise once the condition has held for `set_s`, clear once it has
    /// been false for `clear_s`. Unknown observations change nothing.
    pub fn update(
        &mut self,
        now: DateTime<Utc>,
        active: Option<bool>,
        ident: Option<i64>,
        set_s: f64,
        clear_s: f64,
    ) -> Action {
        match active {
            None => Action::Hold,
            Some(true) => {
                self.false_since = None;
                let since = *self.true_since.get_or_insert(now);
                if self.event_id.is_some() {
                    if ident.is_some() && self.ident != ident {
                        Action::Replace
                    } else {
                        Action::Hold
                    }
                } else if secs(now - since) >= set_s {
                    Action::Raise
                } else {
                    Action::Hold
                }
            }
            Some(false) => {
                self.true_since = None;
                let since = *self.false_since.get_or_insert(now);
                if self.event_id.is_some() && secs(now - since) >= clear_s {
                    Action::Clear
                } else {
                    Action::Hold
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Database side
// ---------------------------------------------------------------------------------------------

/// Persisted detector memory (settings key `event_detector`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DetectorState {
    /// Last inverter status seen (status changes are reported relative to it).
    pub last_status: Option<i64>,
    /// Last local date a daily summary was written for (or skipped).
    pub summary_date: Option<NaiveDate>,
}

/// Write an event. `cond` = condition key (NULL for one-off events, which are stored already
/// cleared). Returns None when an active event for `cond` already exists.
pub async fn insert(
    pool: &PgPool,
    ev: &NewEvent,
    ts: DateTime<Utc>,
    cond: Option<&str>,
) -> sqlx::Result<Option<Event>> {
    sqlx::query_as(&format!(
        "INSERT INTO events (ts, severity, source, kind, code, tag, message, value, data, cond, cleared_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, CASE WHEN $10::text IS NULL THEN $1 END)
         ON CONFLICT (cond) WHERE cleared_at IS NULL AND cond IS NOT NULL DO NOTHING
         RETURNING {EVENT_COLS}"
    ))
    .bind(ts)
    .bind(ev.severity.as_str())
    .bind(&ev.source)
    .bind(&ev.kind)
    .bind(ev.code.and_then(|c| i32::try_from(c).ok()))
    .bind(&ev.tag)
    .bind(&ev.message)
    .bind(ev.value.filter(|v| v.is_finite()))
    .bind(&ev.data)
    .bind(cond)
    .fetch_optional(pool)
    .await
}

async fn clear(pool: &PgPool, id: i64, ts: DateTime<Utc>) -> sqlx::Result<Option<Event>> {
    sqlx::query_as(&format!(
        "UPDATE events SET cleared_at = GREATEST($2, ts) WHERE id = $1 AND cleared_at IS NULL
         RETURNING {EVENT_COLS}"
    ))
    .bind(id)
    .bind(ts)
    .fetch_optional(pool)
    .await
}

type ReadingRow = (String, String, String, DateTime<Utc>, f64);
type SettingRow = (String, Value, DateTime<Utc>);

/// Read the inputs for one step plus the current config and rules.
pub async fn load_inputs(
    pool: &PgPool,
    now: DateTime<Utc>,
) -> anyhow::Result<(Inputs, EventConfig, Vec<Rule>)> {
    let settings: Vec<SettingRow> =
        sqlx::query_as("SELECT key, value, updated_at FROM settings WHERE key = ANY($1)")
            .bind(vec![
                common::settings::COLLECTOR_STATUS,
                RULES_KEY,
                CONFIG_KEY,
            ])
            .fetch_all(pool)
            .await?;
    let mut cfg = EventConfig::default();
    let mut rules: Vec<Rule> = Vec::new();
    let mut collector = None;
    for (key, value, updated_at) in settings {
        match key.as_str() {
            CONFIG_KEY => match serde_json::from_value(value) {
                Ok(c) => cfg = c,
                Err(e) => tracing::warn!("events: ignoring malformed {CONFIG_KEY}: {e}"),
            },
            RULES_KEY => match serde_json::from_value(value) {
                Ok(r) => rules = r,
                Err(e) => tracing::warn!("events: ignoring malformed {RULES_KEY}: {e}"),
            },
            _ => {
                collector = Some(CollectorInfo {
                    updated_at,
                    connected: value["connected"].as_bool().unwrap_or(false),
                    last_error: value["last_error"].as_str().map(str::to_string),
                })
            }
        }
    }
    let mut keys: Vec<String> = [
        "inverter_status",
        "fault_code",
        "derating_mode",
        "inverter_temp",
        "l1_voltage",
        "l2_voltage",
        "l3_voltage",
        "grid_frequency",
        "pv1_voltage",
        "pv2_voltage",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    keys.extend(rules.iter().map(|r| r.tag.clone()));
    let rows: Vec<ReadingRow> = sqlx::query_as(
        "SELECT t.key, t.name, t.unit, l.ts, l.value FROM tag_latest l JOIN tags t ON t.id = l.tag_id
         WHERE t.key = ANY($1)",
    )
    .bind(&keys)
    .fetch_all(pool)
    .await?;
    let newest: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT max(ts) FROM tag_latest")
        .fetch_one(pool)
        .await?;
    let values = rows
        .into_iter()
        .map(|(key, name, unit, ts, value)| {
            (
                key,
                Reading {
                    ts,
                    value,
                    name,
                    unit,
                },
            )
        })
        .collect();
    Ok((
        Inputs {
            now,
            values,
            newest,
            collector,
        },
        cfg,
        rules,
    ))
}

/// Yesterday's energy as a daily-summary event (None when there is no data for the day).
pub async fn daily_summary(
    pool: &PgPool,
    tz: Tz,
    date: NaiveDate,
) -> anyhow::Result<Option<NewEvent>> {
    let src = crate::energy::sources(pool).await?;
    let days = crate::energy::days(pool, &src, tz, date, date).await?;
    let Some(day) = days.first() else {
        return Ok(None);
    };
    let field = |name: &str| {
        crate::energy::FIELDS
            .iter()
            .position(|f| *f == name)
            .and_then(|i| day.vals[i])
            .map(|v| (v * 100.0).round() / 100.0)
    };
    let (g, c, i, e) = (
        field("generation"),
        field("consumption"),
        field("import"),
        field("export"),
    );
    if g.is_none() && c.is_none() && i.is_none() && e.is_none() {
        return Ok(None);
    }
    let f = |v: Option<f64>| v.map_or("n/a".to_string(), |v| format!("{} kWh", fmt_num(v)));
    let mut ev = NewEvent::new(
        Severity::Info,
        "daily_summary",
        "system",
        format!(
            "Daily summary {date}: generated {}, used {}, imported {}, exported {}",
            f(g),
            f(c),
            f(i),
            f(e)
        ),
    );
    ev.value = g;
    ev.data = json!({
        "date": date,
        "generation": g,
        "consumption": c,
        "import": i,
        "export": e,
    });
    Ok(Some(ev))
}

/// The detector: per-condition memory plus persisted state.
#[derive(Debug, Default)]
pub struct Detector {
    pub tracks: HashMap<String, Track>,
    pub state: DetectorState,
    /// The state as last written to settings.
    saved: DetectorState,
    /// Time of the first step (stale data is not reported during the first `stale_s` after a
    /// start, so a restart does not raise a false alarm from pre-downtime timestamps).
    started: Option<DateTime<Utc>>,
}

impl Detector {
    /// Rebuild memory from the active condition events and the persisted state.
    pub async fn load(pool: &PgPool) -> anyhow::Result<Self> {
        let rows: Vec<(i64, String, Option<i64>, DateTime<Utc>)> = sqlx::query_as(
            "SELECT id, cond,
                    CASE WHEN jsonb_typeof(data->'ident') = 'number'
                         THEN (data->>'ident')::numeric::bigint END,
                    ts
             FROM events WHERE cleared_at IS NULL AND cond IS NOT NULL",
        )
        .fetch_all(pool)
        .await?;
        let tracks = rows
            .into_iter()
            .map(|(id, cond, ident, ts)| (cond, Track::active(id, ident, ts)))
            .collect();
        let state = match common::settings::get::<DetectorState>(pool, STATE_KEY).await {
            Ok(s) => s.unwrap_or_default(),
            Err(e) => {
                tracing::warn!("events: ignoring malformed {STATE_KEY}: {e:#}");
                DetectorState::default()
            }
        };
        Ok(Self {
            tracks,
            saved: state.clone(),
            state,
            started: None,
        })
    }

    /// Run one detection pass at `now`. Returns the events written or cleared.
    pub async fn step(
        &mut self,
        pool: &PgPool,
        tz: Tz,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<Event>> {
        let mut changed = Vec::new();
        self.step_into(pool, tz, now, &mut changed).await?;
        Ok(changed)
    }

    /// `step`, collecting written/cleared events into `changed` (kept even when a later write
    /// fails, so the caller can still publish them).
    pub async fn step_into(
        &mut self,
        pool: &PgPool,
        tz: Tz,
        now: DateTime<Utc>,
        changed: &mut Vec<Event>,
    ) -> anyhow::Result<()> {
        let (inp, cfg, rules) = load_inputs(pool, now).await?;

        // Status changes (one-off info events).
        if let Some(s) = inp.fresh("inverter_status", cfg.stale_s).map(|v| v as i64) {
            if let Some(prev) = self.state.last_status.filter(|p| *p != s) {
                let mut ev = NewEvent::new(
                    Severity::Info,
                    "status_change",
                    "status",
                    format!(
                        "Inverter status: {} (was {})",
                        status_text(s),
                        status_text(prev)
                    ),
                )
                .tag("inverter_status", Some(s as f64))
                .code(s);
                ev.data = json!({ "from": prev, "to": s });
                changed.extend(insert(pool, &ev, now, None).await?);
            }
            self.state.last_status = Some(s);
        }

        // Conditions.
        let mut obs = evaluate(&inp, &cfg, &rules);
        let started = *self.started.get_or_insert(now);
        if secs(now - started) < cfg.stale_s {
            for o in obs.iter_mut().filter(|o| o.cond == "stale_data") {
                o.active = None;
            }
        }
        let seen: HashSet<&str> = obs.iter().map(|o| o.cond.as_str()).collect();
        for o in &obs {
            let track = self.tracks.entry(o.cond.clone()).or_default();
            match track.update(now, o.active, o.ident, o.set_s, o.clear_s) {
                Action::Hold => {}
                Action::Raise => raise(pool, track, o, now, changed).await?,
                Action::Clear => {
                    if let Some(id) = track.event_id.take() {
                        changed.extend(clear(pool, id, now).await?);
                    }
                    track.ident = None;
                }
                Action::Replace => {
                    if let Some(id) = track.event_id.take() {
                        changed.extend(clear(pool, id, now).await?);
                    }
                    raise(pool, track, o, now, changed).await?;
                }
            }
        }
        // Conditions that no longer exist (deleted or disabled rules): clear and forget.
        let gone: Vec<String> = self
            .tracks
            .keys()
            .filter(|k| !seen.contains(k.as_str()))
            .cloned()
            .collect();
        for k in gone {
            if let Some(id) = self.tracks.remove(&k).and_then(|t| t.event_id) {
                changed.extend(clear(pool, id, now).await?);
            }
        }

        // Daily summary for yesterday, once, after local midnight.
        let yesterday = now.with_timezone(&tz).date_naive() - Duration::days(1);
        match self.state.summary_date {
            // First run: start with today's summary tomorrow.
            None => self.state.summary_date = Some(yesterday),
            Some(d) if d < yesterday => {
                if cfg.daily_summary {
                    match daily_summary(pool, tz, yesterday).await {
                        Ok(Some(ev)) => changed.extend(insert(pool, &ev, now, None).await?),
                        Ok(None) => {}
                        Err(e) => tracing::warn!("events: daily summary failed: {e:#}"),
                    }
                }
                self.state.summary_date = Some(yesterday);
            }
            Some(_) => {}
        }

        if self.state != self.saved {
            common::settings::set(pool, STATE_KEY, &self.state).await?;
            self.saved = self.state.clone();
        }
        Ok(())
    }
}

/// Raise `o`'s event and remember it. If another writer already has an active event for the
/// condition, adopt that one instead.
async fn raise(
    pool: &PgPool,
    track: &mut Track,
    o: &Obs,
    now: DateTime<Utc>,
    changed: &mut Vec<Event>,
) -> anyhow::Result<()> {
    // Keep the ident with the event so a restart can tell whether it still matches.
    let mut ev = o.event.clone();
    if let (Some(ident), Some(data)) = (o.ident, ev.data.as_object_mut()) {
        data.insert("ident".into(), ident.into());
    }
    match insert(pool, &ev, now, Some(&o.cond)).await? {
        Some(ev) => {
            track.event_id = Some(ev.id);
            changed.push(ev);
        }
        None => {
            let id: Option<i64> =
                sqlx::query_scalar("SELECT id FROM events WHERE cond = $1 AND cleared_at IS NULL")
                    .bind(&o.cond)
                    .fetch_optional(pool)
                    .await?;
            track.event_id = id;
        }
    }
    track.ident = o.ident;
    Ok(())
}

/// `{type:"event", event}` for live WebSocket clients.
pub fn ws_message(ev: &Event) -> std::sync::Arc<str> {
    json!({ "type": "event", "event": ev }).to_string().into()
}

/// Background job: one detector step every `TICK`; new and cleared events are pushed to live
/// WebSocket clients.
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let pool = state.pool.clone();
        let tz = state.cfg.timezone;
        let mut det = loop {
            match Detector::load(&pool).await {
                Ok(d) => break d,
                Err(e) => {
                    tracing::warn!("events: loading detector state failed: {e:#}");
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                }
            }
        };
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut failing = false;
        loop {
            tick.tick().await;
            let mut events = Vec::new();
            let res = det.step_into(&pool, tz, Utc::now(), &mut events).await;
            for ev in &events {
                state.live.publish(ws_message(ev));
            }
            match res {
                Ok(()) => failing = false,
                Err(e) => {
                    // Log once per failure streak.
                    if !failing {
                        tracing::warn!("events: detector step failed: {e:#}");
                    }
                    failing = true;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + s, 0).unwrap()
    }

    fn reading(ts: DateTime<Utc>, value: f64) -> Reading {
        Reading {
            ts,
            value,
            name: String::new(),
            unit: String::new(),
        }
    }

    fn inputs(now: DateTime<Utc>, vals: &[(&str, f64)]) -> Inputs {
        Inputs {
            now,
            values: vals
                .iter()
                .map(|(k, v)| (k.to_string(), reading(now, *v)))
                .collect(),
            newest: Some(now),
            collector: Some(CollectorInfo {
                updated_at: now,
                connected: true,
                last_error: None,
            }),
        }
    }

    fn obs<'a>(o: &'a [Obs], cond: &str) -> &'a Obs {
        o.iter().find(|o| o.cond == cond).unwrap()
    }

    #[test]
    fn decoding() {
        assert_eq!(status_text(0), "Waiting");
        assert_eq!(status_text(1), "Normal");
        assert_eq!(status_text(3), "Fault");
        assert_eq!(status_text(4), "Flash (firmware upgrade)");
        assert_eq!(status_text(42), "Status 42");
        assert_eq!(fault_text(1), "Error 100 (fault code 1)");
        assert_eq!(
            fault_text(25),
            "No AC connection (grid lost) (fault code 25)"
        );
        assert_eq!(
            fault_text(302),
            "No AC connection (grid lost) (fault code 302)"
        );
        assert_eq!(fault_text(9999), "fault code 9999");
        assert_eq!(derating_text(0), "None");
        assert_eq!(derating_text(6), "Inverter temperature");
        assert_eq!(derating_text(77), "derating mode 77");
        assert_eq!(derating_severity(14), Severity::Info);
        assert_eq!(derating_severity(6), Severity::Warning);
    }

    #[test]
    fn hysteresis_raise_and_clear_after_for_s() {
        let mut tr = Track::default();
        // True for less than 30 s: nothing.
        assert_eq!(tr.update(t(0), Some(true), None, 30.0, 30.0), Action::Hold);
        assert_eq!(tr.update(t(25), Some(true), None, 30.0, 30.0), Action::Hold);
        // A false reading resets the timer.
        assert_eq!(
            tr.update(t(28), Some(false), None, 30.0, 30.0),
            Action::Hold
        );
        assert_eq!(tr.update(t(30), Some(true), None, 30.0, 30.0), Action::Hold);
        assert_eq!(tr.update(t(55), Some(true), None, 30.0, 30.0), Action::Hold);
        // Unknown readings neither raise nor reset.
        assert_eq!(tr.update(t(58), None, None, 30.0, 30.0), Action::Hold);
        assert_eq!(
            tr.update(t(60), Some(true), None, 30.0, 30.0),
            Action::Raise
        );
        tr.event_id = Some(1);
        assert_eq!(tr.update(t(65), Some(true), None, 30.0, 30.0), Action::Hold);
        // Flapping does not clear: false must last 30 s.
        assert_eq!(
            tr.update(t(70), Some(false), None, 30.0, 30.0),
            Action::Hold
        );
        assert_eq!(tr.update(t(90), Some(true), None, 30.0, 30.0), Action::Hold);
        assert_eq!(
            tr.update(t(95), Some(false), None, 30.0, 30.0),
            Action::Hold
        );
        assert_eq!(
            tr.update(t(120), Some(false), None, 30.0, 30.0),
            Action::Hold
        );
        assert_eq!(
            tr.update(t(125), Some(false), None, 30.0, 30.0),
            Action::Clear
        );
    }

    #[test]
    fn immediate_conditions_and_ident_change() {
        let mut tr = Track::default();
        assert_eq!(
            tr.update(t(0), Some(false), Some(0), 0.0, 0.0),
            Action::Hold
        );
        assert_eq!(
            tr.update(t(5), Some(true), Some(25), 0.0, 0.0),
            Action::Raise
        );
        tr.event_id = Some(7);
        tr.ident = Some(25);
        assert_eq!(
            tr.update(t(10), Some(true), Some(25), 0.0, 0.0),
            Action::Hold
        );
        assert_eq!(
            tr.update(t(15), Some(true), Some(30), 0.0, 0.0),
            Action::Replace
        );
        tr.ident = Some(30);
        // Unknown ident (e.g. a stale fault_code while the status still says fault): keep.
        assert_eq!(tr.update(t(17), Some(true), None, 0.0, 0.0), Action::Hold);
        assert_eq!(
            tr.update(t(20), Some(false), Some(0), 0.0, 0.0),
            Action::Clear
        );
    }

    #[test]
    fn fault_and_derating() {
        let cfg = EventConfig::default();
        let o = evaluate(
            &inputs(
                t(0),
                &[
                    ("inverter_status", 3.0),
                    ("fault_code", 302.0),
                    ("derating_mode", 0.0),
                ],
            ),
            &cfg,
            &[],
        );
        let f = obs(&o, "fault");
        assert_eq!(f.active, Some(true));
        assert_eq!(f.ident, Some(302));
        assert_eq!(f.event.severity, Severity::Fault);
        assert_eq!(
            f.event.message,
            "Inverter fault: No AC connection (grid lost) (fault code 302)"
        );
        assert_eq!(obs(&o, "derating").active, Some(false));
        // Status fault without a code.
        let o = evaluate(
            &inputs(t(0), &[("inverter_status", 3.0), ("fault_code", 0.0)]),
            &cfg,
            &[],
        );
        assert_eq!(obs(&o, "fault").active, Some(true));
        assert_eq!(obs(&o, "fault").event.message, "Inverter in fault state");
        // Normal.
        let o = evaluate(
            &inputs(
                t(0),
                &[
                    ("inverter_status", 1.0),
                    ("fault_code", 0.0),
                    ("derating_mode", 6.0),
                ],
            ),
            &cfg,
            &[],
        );
        assert_eq!(obs(&o, "fault").active, Some(false));
        let d = obs(&o, "derating");
        assert_eq!(d.active, Some(true));
        assert_eq!(d.event.message, "Inverter derating: Inverter temperature");
        assert_eq!(d.event.severity, Severity::Warning);
        // Missing data: unknown.
        let o = evaluate(&inputs(t(0), &[]), &cfg, &[]);
        assert_eq!(obs(&o, "fault").active, None);
        assert_eq!(obs(&o, "over_temperature").active, None);
    }

    #[test]
    fn stale_readings_are_unknown() {
        let cfg = EventConfig::default();
        let mut inp = inputs(t(100), &[]);
        inp.values.insert("fault_code".into(), reading(t(0), 25.0));
        let o = evaluate(&inp, &cfg, &[]);
        assert_eq!(obs(&o, "fault").active, None);
    }

    #[test]
    fn grid_and_temperature_limits() {
        let cfg = EventConfig::default();
        let o = evaluate(
            &inputs(
                t(0),
                &[
                    ("l1_voltage", 240.0),
                    ("l2_voltage", 255.1),
                    ("l3_voltage", 0.0),
                    ("grid_frequency", 50.6),
                    ("inverter_temp", 70.0),
                    ("pv1_voltage", 1050.0),
                ],
            ),
            &cfg,
            &[],
        );
        assert_eq!(obs(&o, "grid_voltage:l1_voltage").active, Some(false));
        assert_eq!(obs(&o, "grid_voltage:l2_voltage").active, Some(true));
        assert_eq!(
            obs(&o, "grid_voltage:l2_voltage").event.message,
            "l2_voltage 255.1 V outside 216–253 V"
        );
        // 0 V = not measured.
        assert_eq!(obs(&o, "grid_voltage:l3_voltage").active, None);
        assert_eq!(obs(&o, "grid_frequency").active, Some(true));
        assert_eq!(obs(&o, "grid_frequency").set_s, 30.0);
        assert_eq!(obs(&o, "over_temperature").active, Some(true));
        assert_eq!(obs(&o, "pv_voltage:pv1_voltage").active, Some(true));
        assert_eq!(obs(&o, "pv_voltage:pv2_voltage").active, None);
    }

    #[test]
    fn collector_conditions() {
        let cfg = EventConfig::default();
        let mut inp = inputs(t(0), &[]);
        inp.collector = Some(CollectorInfo {
            updated_at: t(0),
            connected: false,
            last_error: Some("timeout".into()),
        });
        let o = evaluate(&inp, &cfg, &[]);
        let d = obs(&o, "collector_disconnected");
        assert_eq!(d.active, Some(true));
        assert_eq!(
            d.event.message,
            "Collector disconnected from the inverter: timeout"
        );
        assert_eq!(obs(&o, "stale_data").active, Some(false));
        // Connected, but no new values for 90 s.
        inp.collector = Some(CollectorInfo {
            updated_at: t(0),
            connected: true,
            last_error: None,
        });
        inp.newest = Some(t(-90));
        let o = evaluate(&inp, &cfg, &[]);
        assert_eq!(obs(&o, "collector_disconnected").active, Some(false));
        assert_eq!(obs(&o, "stale_data").active, Some(true));
        assert_eq!(obs(&o, "stale_data").event.message, "No new data for 90 s");
        // Collector silent for 120 s.
        inp.now = t(120);
        let o = evaluate(&inp, &cfg, &[]);
        assert_eq!(obs(&o, "collector_disconnected").active, None);
        assert_eq!(
            obs(&o, "stale_data").event.message,
            "Collector not running: no status update for 120 s"
        );
        // No collector ever: unknown.
        inp.collector = None;
        let o = evaluate(&inp, &cfg, &[]);
        assert_eq!(obs(&o, "stale_data").active, None);
    }

    fn rule(tag: &str, op: Op, value: f64) -> Rule {
        Rule {
            id: String::new(),
            tag: tag.into(),
            op,
            value,
            for_s: 10.0,
            severity: Severity::Info,
            message: String::new(),
            enabled: true,
        }
    }

    #[test]
    fn rules_evaluate_and_render() {
        let cfg = EventConfig::default();
        let mut r = rule("pv_power", Op::Gt, 100.0);
        r.id = "r1".into();
        let mut inp = inputs(t(0), &[("pv_power", 250.5)]);
        inp.values.get_mut("pv_power").unwrap().unit = "W".into();
        inp.values.get_mut("pv_power").unwrap().name = "Solar DC Power".into();
        let o = evaluate(&inp, &cfg, std::slice::from_ref(&r));
        let ro = obs(&o, "rule:r1");
        assert_eq!(ro.active, Some(true));
        assert_eq!(ro.set_s, 10.0);
        assert_eq!(ro.event.message, "Solar DC Power > 100 W (now 250.5 W)");
        r.message = "{tag} is {value} (limit {threshold})".into();
        assert_eq!(
            rule_message(&r, "PV", "W", 99.123),
            "PV is 99.12 (limit 100)"
        );
        // Disabled rules are not evaluated.
        r.enabled = false;
        let o = evaluate(&inp, &cfg, &[r]);
        assert!(!o.iter().any(|o| o.cond == "rule:r1"));
        for (op, a, b, want) in [
            (Op::Gt, 2.0, 1.0, true),
            (Op::Lt, 2.0, 1.0, false),
            (Op::Ge, 1.0, 1.0, true),
            (Op::Le, 1.0, 1.0, true),
            (Op::Eq, 1.0, 1.0, true),
            (Op::Eq, 1.0, 1.5, false),
        ] {
            assert_eq!(op.eval(a, b), want, "{op:?}");
        }
    }

    #[test]
    fn rule_ident_tracks_definition() {
        let a = rule("pv_power", Op::Gt, 100.0);
        let mut b = a.clone();
        b.for_s = 99.0;
        b.enabled = false;
        assert_eq!(rule_ident(&a), rule_ident(&b));
        b.value = 101.0;
        assert_ne!(rule_ident(&a), rule_ident(&b));
        let mut c = a.clone();
        c.severity = Severity::Fault;
        assert_ne!(rule_ident(&a), rule_ident(&c));
    }

    #[test]
    fn rule_validation() {
        let tags: HashSet<String> = ["pv_power", "fault_code"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut a = rule("pv_power", Op::Gt, 1.0);
        a.id = "r3".into();
        let b = rule("fault_code", Op::Eq, 25.0);
        let out = validate_rules(vec![a.clone(), b.clone()], &tags).unwrap();
        assert_eq!(out[0].id, "r3");
        assert!(out[1].id.starts_with('r') && out[1].id.len() == 9 && out[1].id != "r3");
        assert!(validate_rules(vec![rule("nope", Op::Gt, 1.0)], &tags).is_err());
        let mut bad = b.clone();
        bad.value = f64::NAN;
        assert!(validate_rules(vec![bad], &tags).is_err());
        let mut bad = b.clone();
        bad.for_s = -1.0;
        assert!(validate_rules(vec![bad], &tags).is_err());
        let mut dup = b.clone();
        dup.id = "r3".into();
        assert!(validate_rules(vec![a.clone(), dup], &tags).is_err());
        let mut bad_id = b.clone();
        bad_id.id = "has space".into();
        assert!(validate_rules(vec![bad_id], &tags).is_err());
        // Ops parse from their symbols only.
        let r: Result<Rule, _> =
            serde_json::from_value(json!({"tag":"pv_power","op":"=>","value":1}));
        assert!(r.is_err());
        let r: Rule =
            serde_json::from_value(json!({"tag":"pv_power","op":">=","value":1})).unwrap();
        assert_eq!(r.op, Op::Ge);
        assert_eq!(r.severity, Severity::Warning);
        assert!(r.enabled);
    }

    #[test]
    fn config_validation() {
        assert!(EventConfig::default().validate().is_ok());
        let c = EventConfig {
            grid_v_min: 260.0,
            ..Default::default()
        };
        assert!(c.validate().is_err());
        let c = EventConfig {
            stale_s: 5.0,
            ..Default::default()
        };
        assert!(c.validate().is_err());
        let c = EventConfig {
            temp_for_s: f64::INFINITY,
            ..Default::default()
        };
        assert!(c.validate().is_err());
        let c: EventConfig = serde_json::from_value(json!({"temp_warn_c": 65})).unwrap();
        assert_eq!(c.temp_warn_c, 65.0);
        assert_eq!(c.grid_v_max, 253.0);
    }
}
