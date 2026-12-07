//! Generates a plausible SPH hybrid system: PV bell curve with clouds, house load,
//! battery charge/discharge, grid import/export, and matching energy counters.
use std::collections::HashMap;

use chrono::{DateTime, Timelike, Utc};
use chrono_tz::Tz;
use common::registers::Tag;
use rand::Rng;

pub struct Simulator {
    tz: Tz,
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

impl Simulator {
    pub fn new(tz: Tz) -> Self {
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
            last: None,
            day: None,
            soc: 55.0,
            cloud: 1.0,
            e,
        }
    }

    fn add(&mut self, k: &'static str, kwh: f64) {
        let v = self.e.get_mut(k).expect("known key");
        v.0 += kwh;
        v.1 += kwh;
    }

    /// Advance the simulation to `now` and return (tag_id, value) for every enabled tag it knows.
    pub fn step(&mut self, now: DateTime<Utc>, tags: &[Tag]) -> Vec<(i32, f64)> {
        let mut rng = rand::thread_rng();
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
        let ac = pv * 0.97;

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

        let surplus = ac - load;
        let (mut charge, mut discharge) = (0.0, 0.0);
        if surplus > 0.0 && self.soc < 100.0 {
            charge = surplus.min(BAT_MAX_W);
        } else if surplus < 0.0 && self.soc > 10.0 {
            discharge = (-surplus).min(BAT_MAX_W);
        }
        self.soc =
            (self.soc + (charge - discharge) * dt_h / 1000.0 / BAT_KWH * 100.0).clamp(0.0, 100.0);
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

        let v_l1 = 240.0 + rng.gen_range(-3.0..3.0);
        let e = |k: &str, total: bool| {
            let v = self.e[k];
            ((if total { v.1 } else { v.0 }) * 10.0).floor() / 10.0
        };
        let pv1_v = if sun > 0.0 { 360.0 + 40.0 * sun } else { 0.0 };
        let pv2_v = if sun > 0.0 { 350.0 + 38.0 * sun } else { 0.0 };

        let mut value = |key: &str| -> Option<f64> {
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
                "grid_frequency" => 50.0 + rng.gen_range(-0.05..0.05),
                "l1_voltage" => v_l1,
                "l2_voltage" | "l3_voltage" | "l2_current" | "l3_current" | "l2_power"
                | "l3_power" => 0.0,
                "l1_current" => ac / v_l1,
                "l1_power" => ac,
                "work_time_total" => 21000.0,
                "ipm_temp" => 30.0 + 22.0 * (ac / PV_PEAK_W),
                "bus_voltage_p" => 380.0,
                "bus_voltage_n" => 380.0,
                "storage_status" => {
                    if charge > 0.0 {
                        2.0
                    } else if discharge > 0.0 {
                        3.0
                    } else {
                        1.0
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
                _ => return None,
            })
        };
        tags.iter()
            .filter_map(|t| value(&t.key).map(|v| (t.id, (v * 1000.0).round() / 1000.0)))
            .collect()
    }
}
