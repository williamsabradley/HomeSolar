//! Generates a plausible SPH hybrid system: PV bell curve with clouds, house load,
//! battery charge/discharge, grid import/export, and matching energy counters.
use std::collections::HashMap;

use chrono::{DateTime, Timelike, Utc};
use chrono_tz::Tz;
use common::registers::Tag;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

#[derive(Clone)]
pub struct Simulator {
    tz: Tz,
    rng: StdRng,
    last: Option<DateTime<Utc>>,
    day: Option<chrono::NaiveDate>,
    soc: f64,
    cloud: f64,
    /// Energy accumulators in kWh: (today, lifetime)
    e: HashMap<&'static str, (f64, f64)>,
}

const PV_PEAK_W: f64 = 6600.0;
const BAT_KWH: f64 = 10.0;
const BAT_MAX_W: f64 = 3000.0;
/// Battery reserve: discharging stops at this state of charge (%).
const BAT_MIN_SOC: f64 = 10.0;
/// Round-trip losses applied to the stored energy (not to the AC-side power balance).
const BAT_EFF: f64 = 0.95;
/// DC to AC conversion efficiency.
pub const INV_EFF: f64 = 0.97;

impl Simulator {
    /// Simulator with a random seed.
    pub fn new(tz: Tz) -> Self {
        Self::with_seed(tz, rand::random())
    }

    /// Deterministic simulator: the same seed and sequence of `step` times give the same output.
    pub fn with_seed(tz: Tz, seed: u64) -> Self {
        let mut e = HashMap::new();
        for (k, life) in [
            ("gen", 8000.0),
            ("import", 3500.0),
            ("export", 4200.0),
            ("charge", 1500.0),
            ("discharge", 1400.0),
            ("load", 7200.0),
            ("pv1", 4100.0),
            ("pv2", 3900.0),
        ] {
            e.insert(k, (0.0, life));
        }
        Self {
            tz,
            rng: StdRng::seed_from_u64(seed),
            last: None,
            day: None,
            soc: 55.0,
            cloud: 1.0,
            e,
        }
    }

    /// Continue from previously stored values `(key, ts, value)` so lifetime counters never go
    /// backwards across restarts and today's counters carry on within the same local day.
    pub fn restore(&mut self, rows: &[(&str, DateTime<Utc>, f64)]) {
        const MAP: [(&str, &str, &str); 8] = [
            ("gen", "gen_today", "gen_total"),
            ("import", "import_today", "import_total"),
            ("export", "export_today", "export_total"),
            ("charge", "charge_today", "charge_total"),
            ("discharge", "discharge_today", "discharge_total"),
            ("load", "load_today", "load_total"),
            ("pv1", "pv1_energy_today", "pv1_energy_total"),
            ("pv2", "pv2_energy_today", "pv2_energy_total"),
        ];
        let get = |key: &str| {
            rows.iter()
                .find(|r| r.0 == key && r.2.is_finite() && r.2 >= 0.0)
        };
        let mut day: Option<chrono::NaiveDate> = None;
        for (acc, today, total) in MAP {
            let e = self.e.get_mut(acc).expect("known key");
            if let Some(&(_, _, v)) = get(total) {
                e.1 = e.1.max(v);
            }
            if let Some(&(_, ts, v)) = get(today) {
                e.0 = v;
                let d = ts.with_timezone(&self.tz).date_naive();
                day = Some(day.map_or(d, |x| x.max(d)));
            }
        }
        if day.is_some() {
            self.day = day;
        }
        if let Some(&(_, _, soc)) = get("battery_soc") {
            self.soc = soc.clamp(0.0, 100.0);
        }
    }

    fn add(&mut self, k: &'static str, kwh: f64) {
        let v = self.e.get_mut(k).expect("known key");
        v.0 += kwh;
        v.1 += kwh;
    }

    /// Advance the simulation to `now` and return (tag_id, value) for every enabled tag it knows.
    pub fn step(&mut self, now: DateTime<Utc>, tags: &[Tag]) -> Vec<(i32, f64)> {
        let rng = &mut self.rng;
        let local = now.with_timezone(&self.tz);
        let dt_h = self
            .last
            .map(|l| (now - l).num_milliseconds() as f64 / 3.6e6)
            .unwrap_or(0.0)
            .clamp(0.0, 1.0);
        self.last = Some(now);
        if self.day != Some(local.date_naive()) {
            self.day = Some(local.date_naive());
            for v in self.e.values_mut() {
                v.0 = 0.0;
            }
        }

        let hour =
            local.hour() as f64 + local.minute() as f64 / 60.0 + local.second() as f64 / 3600.0;
        // Sun between 06:00 and 18:30
        let sun = if (6.0..18.5).contains(&hour) {
            (std::f64::consts::PI * (hour - 6.0) / 12.5).sin().powf(1.3)
        } else {
            0.0
        };
        self.cloud = (self.cloud + rng.gen_range(-0.08..0.08)).clamp(0.35, 1.0);
        let pv1 = PV_PEAK_W * 0.52 * sun * self.cloud;
        let pv2 = PV_PEAK_W * 0.48 * sun * (self.cloud * 0.97);
        let pv = pv1 + pv2;
        let ac = pv * INV_EFF;

        let evening = if (17.0..22.0).contains(&hour) {
            1200.0
        } else {
            0.0
        };
        let morning = if (6.5..8.5).contains(&hour) {
            700.0
        } else {
            0.0
        };
        let spike = if rng.gen_bool(0.03) {
            rng.gen_range(1000.0..2500.0)
        } else {
            0.0
        };
        let load = 350.0 + evening + morning + spike + rng.gen_range(0.0..120.0);
        let v_l1 = 240.0 + rng.gen_range(-3.0..3.0);
        let freq = 50.0 + rng.gen_range(-0.05..0.05);

        let surplus = ac - load;
        let (mut charge, mut discharge) = (0.0, 0.0);
        if surplus > 0.0 && self.soc < 100.0 {
            // Taper the charge rate above 90 % like a real BMS.
            let taper = if self.soc > 90.0 {
                ((100.0 - self.soc) / 10.0).max(0.1)
            } else {
                1.0
            };
            charge = surplus.min(BAT_MAX_W * taper);
        } else if surplus < 0.0 && self.soc > BAT_MIN_SOC {
            discharge = (-surplus).min(BAT_MAX_W);
        }
        let stored_kwh = (charge * BAT_EFF - discharge / BAT_EFF) * dt_h / 1000.0;
        self.soc = (self.soc + stored_kwh / BAT_KWH * 100.0).clamp(0.0, 100.0);
        let grid = load - ac + charge - discharge; // + import, - export
        let (import, export) = (grid.max(0.0), (-grid).max(0.0));

        self.add("gen", ac * dt_h / 1000.0);
        self.add("pv1", pv1 * dt_h / 1000.0);
        self.add("pv2", pv2 * dt_h / 1000.0);
        self.add("load", load * dt_h / 1000.0);
        self.add("import", import * dt_h / 1000.0);
        self.add("export", export * dt_h / 1000.0);
        self.add("charge", charge * dt_h / 1000.0);
        self.add("discharge", discharge * dt_h / 1000.0);

        let e = |k: &str, total: bool| {
            let v = self.e[k];
            ((if total { v.1 } else { v.0 }) * 10.0).floor() / 10.0
        };
        let pv1_v = if sun > 0.0 { 360.0 + 40.0 * sun } else { 0.0 };
        let pv2_v = if sun > 0.0 { 350.0 + 38.0 * sun } else { 0.0 };

        let value = |key: &str| -> Option<f64> {
            Some(match key {
                "inverter_status" => {
                    if sun > 0.0 || discharge > 0.0 {
                        1.0
                    } else {
                        0.0
                    }
                }
                "pv_power" => pv,
                "ac_power" => ac,
                "gen_today" => e("gen", false),
                "gen_total" => e("gen", true),
                "inverter_temp" => 28.0 + 18.0 * (ac / PV_PEAK_W),
                "max_output_power" => 6000.0,
                "derating_mode" | "fault_code" => 0.0,
                "pv1_voltage" => pv1_v,
                "pv1_current" => {
                    if pv1_v > 0.0 {
                        pv1 / pv1_v
                    } else {
                        0.0
                    }
                }
                "pv1_power" => pv1,
                "pv2_voltage" => pv2_v,
                "pv2_current" => {
                    if pv2_v > 0.0 {
                        pv2 / pv2_v
                    } else {
                        0.0
                    }
                }
                "pv2_power" => pv2,
                "pv1_energy_today" => e("pv1", false),
                "pv2_energy_today" => e("pv2", false),
                "pv1_energy_total" => e("pv1", true),
                "pv2_energy_total" => e("pv2", true),
                "pv_energy_total" => e("pv1", true) + e("pv2", true),
                "grid_frequency" => freq,
                // Three-phase output (MOD TL3-XH): AC power split evenly across L1-L3.
                "l1_voltage" => v_l1,
                "l2_voltage" => v_l1 + 6.0,
                "l3_voltage" => v_l1 + 7.0,
                "l1_current" => ac / 3.0 / v_l1,
                "l2_current" => ac / 3.0 / (v_l1 + 6.0),
                "l3_current" => ac / 3.0 / (v_l1 + 7.0),
                "l2_power" | "l3_power" => ac / 3.0,
                "l12_voltage" => (v_l1 + 3.0) * 3f64.sqrt(),
                "l23_voltage" => (v_l1 + 6.5) * 3f64.sqrt(),
                "l31_voltage" => (v_l1 + 3.5) * 3f64.sqrt(),
                "reactive_power" => 8.0,
                "l1_power" => ac / 3.0,
                "work_time_total" => 21000.0,
                "ipm_temp" => 30.0 + 22.0 * (ac / PV_PEAK_W),
                "bus_voltage_p" => 380.0,
                "bus_voltage_n" => 380.0,
                "boost_temp" => 29.0 + 15.0 * (ac / PV_PEAK_W),
                "battery_soh" => 98.0,
                "priority_mode" => 0.0,
                "storage_status" => {
                    // Growatt SPH work mode: 5-8 = normal operation (see registers.yaml)
                    if charge > 0.0 {
                        6.0
                    } else if discharge > 0.0 {
                        7.0
                    } else {
                        5.0
                    }
                }
                "battery_discharge_power" => discharge,
                "battery_charge_power" => charge,
                "battery_voltage" => 48.0 + 6.0 * self.soc / 100.0,
                "battery_soc" => self.soc.round(),
                "battery_temp" => 24.0 + (charge + discharge) / 400.0,
                "grid_import_power" => import,
                "grid_export_power" => export,
                "load_power" => load,
                "import_today" => e("import", false),
                "import_total" => e("import", true),
                "export_today" => e("export", false),
                "export_total" => e("export", true),
                "discharge_today" => e("discharge", false),
                "discharge_total" => e("discharge", true),
                "charge_today" => e("charge", false),
                "charge_total" => e("charge", true),
                "load_today" => e("load", false),
                "load_total" => e("load", true),
                // PV3-PV8 inputs exist in the register map but are not wired on the owner's inverter.
                k if k.starts_with("pv")
                    && k.as_bytes()
                        .get(2)
                        .is_some_and(|c| (b'3'..=b'8').contains(c))
                    && k.as_bytes().get(3) == Some(&b'_') =>
                {
                    0.0
                }
                _ => return None,
            })
        };
        tags.iter()
            .filter_map(|t| value(&t.key).map(|v| (t.id, (v * 1000.0).round() / 1000.0)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use common::registers::RegisterFile;

    fn catalog() -> Vec<Tag> {
        let f = RegisterFile::load(concat!(env!("CARGO_MANIFEST_DIR"), "/../../registers.yaml"))
            .unwrap();
        f.registers
            .into_iter()
            .enumerate()
            .map(|(i, r)| Tag {
                id: i as i32 + 1,
                key: r.key,
                name: r.name,
                grp: r.grp,
                address: r.address as i32,
                fc: r.fc as i16,
                dtype: r.dtype.as_str().into(),
                scale: r.scale,
                unit: r.unit,
                kind: r.kind,
                enabled: true,
                verified: r.verified,
                description: r.description,
                source: "modbus".into(),
                expression: None,
            })
            .collect()
    }

    type Step = (DateTime<Utc>, HashMap<String, f64>);

    /// Run `hours` of 1-minute steps starting at `start`, returning each step's values by key.
    fn run(seed: u64, tz: Tz, start: DateTime<Utc>, hours: i64) -> Vec<Step> {
        let tags = catalog();
        let keys: HashMap<i32, String> = tags.iter().map(|t| (t.id, t.key.clone())).collect();
        let mut sim = Simulator::with_seed(tz, seed);
        (0..hours * 60)
            .map(|m| {
                let now = start + chrono::Duration::minutes(m);
                let v = sim.step(now, &tags);
                (
                    now,
                    v.into_iter()
                        .map(|(id, x)| (keys[&id].clone(), x))
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn restore_continues_counters() {
        let tags = catalog();
        let keys: HashMap<i32, String> = tags.iter().map(|t| (t.id, t.key.clone())).collect();
        let tz = chrono_tz::Australia::Perth;
        let stored = Utc.with_ymd_and_hms(2026, 1, 10, 3, 0, 0).unwrap(); // 11:00 local
        let mut sim = Simulator::with_seed(tz, 5);
        sim.restore(&[
            ("gen_total", stored, 99999.5),
            ("gen_today", stored, 12.5),
            ("load_total", stored, 10.0), // lower than the default: ignored
            ("battery_soc", stored, 80.0),
        ]);
        let step = |sim: &mut Simulator, now| -> HashMap<String, f64> {
            sim.step(now, &tags)
                .into_iter()
                .map(|(id, v)| (keys[&id].clone(), v))
                .collect()
        };
        // Same local day: today continues.
        let v = step(&mut sim, stored + chrono::Duration::minutes(5));
        assert!(v["gen_total"] >= 99999.5, "{}", v["gen_total"]);
        assert!(v["gen_today"] >= 12.5, "{}", v["gen_today"]);
        assert!(v["load_total"] >= 7200.0);
        assert_eq!(v["battery_soc"], 80.0);
        // Next local day: today resets, total keeps going.
        let v = step(&mut sim, stored + chrono::Duration::hours(14));
        assert!(v["gen_today"] < 0.1);
        assert!(v["gen_total"] >= 99999.5);
    }

    #[test]
    fn deterministic_with_seed() {
        let start = Utc.with_ymd_and_hms(2026, 3, 1, 0, 0, 0).unwrap();
        let a = run(42, chrono_tz::UTC, start, 12);
        let b = run(42, chrono_tz::UTC, start, 12);
        let c = run(43, chrono_tz::UTC, start, 12);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn covers_catalog() {
        let tags = catalog();
        let mut sim = Simulator::with_seed(chrono_tz::UTC, 1);
        let v = sim.step(Utc::now(), &tags);
        assert_eq!(
            v.len(),
            tags.len(),
            "simulator should produce every catalog tag"
        );
    }

    #[test]
    fn energy_balance_and_bounds() {
        let start = Utc.with_ymd_and_hms(2026, 1, 10, 0, 0, 0).unwrap();
        for (now, v) in run(7, chrono_tz::Australia::Perth, start, 48) {
            let supply = v["ac_power"] + v["grid_import_power"] + v["battery_discharge_power"];
            let demand = v["load_power"] + v["grid_export_power"] + v["battery_charge_power"];
            assert!(
                (supply - demand).abs() < 0.01,
                "{now}: {supply} vs {demand}"
            );
            assert!((v["ac_power"] - v["pv_power"] * INV_EFF).abs() < 0.01);
            assert!((v["pv_power"] - v["pv1_power"] - v["pv2_power"]).abs() < 0.01);
            assert!((0.0..=100.0).contains(&v["battery_soc"]));
            // Never import and export, or charge and discharge, at the same time.
            assert!(v["grid_import_power"] == 0.0 || v["grid_export_power"] == 0.0);
            assert!(v["battery_charge_power"] == 0.0 || v["battery_discharge_power"] == 0.0);
            assert!(
                v.values().all(|x| x.is_finite() && *x >= 0.0),
                "{now}: {v:?}"
            );
        }
    }

    #[test]
    fn counters_monotonic_and_daily_reset_at_local_midnight() {
        let tz = chrono_tz::Australia::Perth; // UTC+8: local midnight is 16:00 UTC
        let start = Utc.with_ymd_and_hms(2026, 1, 10, 0, 0, 0).unwrap();
        let steps = run(3, tz, start, 72);
        let totals = [
            "gen_total",
            "import_total",
            "export_total",
            "charge_total",
            "discharge_total",
            "load_total",
            "pv1_energy_total",
            "pv2_energy_total",
            "pv_energy_total",
        ];
        let dailies = [
            "gen_today",
            "import_today",
            "export_today",
            "charge_today",
            "discharge_today",
            "load_today",
            "pv1_energy_today",
            "pv2_energy_today",
        ];
        let mut resets = 0;
        for w in steps.windows(2) {
            let ((t0, a), (t, b)) = (&w[0], &w[1]);
            for k in totals {
                assert!(b[k] >= a[k], "{k} went backwards at {t}");
            }
            let local = t.with_timezone(&tz);
            let new_day = local.date_naive() != t0.with_timezone(&tz).date_naive();
            for k in dailies {
                if new_day {
                    assert!(b[k] <= 0.1, "{k} not reset at local midnight {local}");
                } else {
                    assert!(b[k] >= a[k], "{k} went backwards at {local}");
                }
            }
            if new_day {
                resets += 1;
                assert_eq!((local.hour(), local.minute()), (0, 0));
            }
        }
        assert_eq!(resets, 3);
        // A complete local day (11 Jan, Perth) accumulates sensible, balanced energy.
        let last_minute = Utc.with_ymd_and_hms(2026, 1, 11, 15, 59, 0).unwrap();
        let d = &steps.iter().find(|(t, _)| *t == last_minute).unwrap().1;
        assert!((15.0..60.0).contains(&d["gen_today"]), "{d:?}");
        assert!((5.0..40.0).contains(&d["load_today"]), "{d:?}");
        let supply = d["gen_today"] + d["import_today"] + d["discharge_today"];
        let demand = d["load_today"] + d["export_today"] + d["charge_today"];
        assert!((supply - demand).abs() < 0.5, "{supply} vs {demand}");
    }
}
