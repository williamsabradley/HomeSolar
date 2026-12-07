//! Sanity filtering of readings before they are stored.
//!
//! * Raw sentinel values that Growatt firmware uses for "not available" (0xFFFF, 0xFFFFFFFF,
//!   and the minimum value of the signed types) are discarded at decode time.
//! * `counter` tags (monotonic lifetime totals) that go backwards are skipped. A genuine reset
//!   (counter cleared, inverter replaced) is accepted once the lower value has been seen on
//!   `RESET_CONFIRM` consecutive polls.
use std::collections::HashMap;

use common::registers::{DType, Tag};

/// Allowed backwards drift for counters (absolute, in scaled units) to absorb float noise;
/// a relative 1e-9 of the value is added on top.
pub const COUNTER_EPSILON: f64 = 1e-6;

fn eps(v: f64) -> f64 {
    COUNTER_EPSILON + v.abs() * 1e-9
}
/// Consecutive lower readings needed to accept a counter reset.
pub const RESET_CONFIRM: u32 = 3;

/// Decode raw words, returning `None` for sentinel ("no data") values or short input.
pub fn decode(dtype: DType, words: &[u16]) -> Option<f64> {
    let sentinel = match dtype {
        DType::U16 => words.first() == Some(&0xFFFF),
        DType::I16 => words.first() == Some(&0x8000),
        DType::U32 => words.get(..2) == Some(&[0xFFFF, 0xFFFF]),
        DType::I32 => words.get(..2) == Some(&[0x8000, 0x0000]),
    };
    if sentinel {
        return None;
    }
    dtype.decode(words).filter(|v| v.is_finite())
}

#[derive(Debug, Default)]
pub struct Filter {
    /// Last accepted value per counter tag.
    last: HashMap<i32, f64>,
    /// Pending lower value and how many consecutive polls it has been seen.
    pending: HashMap<i32, (f64, u32)>,
}

impl Filter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget state (e.g. when the data source changes).
    pub fn reset(&mut self) {
        self.last.clear();
        self.pending.clear();
    }

    /// Use `value` as the last accepted reading of counter `id` if none is known yet (e.g. the
    /// last stored value after a restart), so a glitched first reading cannot become the
    /// baseline.
    pub fn seed(&mut self, id: i32, value: f64) {
        if value.is_finite() {
            self.last.entry(id).or_insert(value);
        }
    }

    /// Drop invalid samples from `values` (tag_id, value) in place.
    pub fn apply(&mut self, tags: &[Tag], values: &mut Vec<(i32, f64)>) {
        let kinds: HashMap<i32, &str> = tags.iter().map(|t| (t.id, t.kind.as_str())).collect();
        values.retain(|&(id, v)| {
            if !v.is_finite() {
                tracing::debug!(tag_id = id, "discarding non-finite value");
                return false;
            }
            if kinds.get(&id) != Some(&"counter") {
                return true;
            }
            self.accept_counter(id, v)
        });
    }

    fn accept_counter(&mut self, id: i32, v: f64) -> bool {
        let Some(&last) = self.last.get(&id) else {
            self.last.insert(id, v);
            return true;
        };
        if v >= last - eps(last) {
            self.pending.remove(&id);
            self.last.insert(id, v.max(last));
            return true;
        }
        // Went backwards: hold it until confirmed as a genuine reset.
        let entry = self.pending.entry(id).or_insert((v, 0));
        if v >= entry.0 - eps(entry.0) {
            entry.1 += 1;
        } else {
            *entry = (v, 1);
        }
        entry.0 = v;
        if entry.1 >= RESET_CONFIRM {
            tracing::info!(tag_id = id, from = last, to = v, "counter reset accepted");
            self.pending.remove(&id);
            self.last.insert(id, v);
            true
        } else {
            tracing::debug!(tag_id = id, last, value = v, "discarding backwards counter");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modbus::tests::tag;

    #[test]
    fn sentinels_rejected() {
        assert_eq!(decode(DType::U16, &[0xFFFF]), None);
        assert_eq!(decode(DType::U16, &[0xFFFE]), Some(65534.0));
        assert_eq!(decode(DType::I16, &[0xFFFF]), Some(-1.0));
        assert_eq!(decode(DType::I16, &[0x8000]), None);
        assert_eq!(decode(DType::U32, &[0xFFFF, 0xFFFF]), None);
        assert_eq!(decode(DType::U32, &[0xFFFF, 0xFFFE]), Some(4294967294.0));
        assert_eq!(decode(DType::I32, &[0xFFFF, 0xFFFF]), Some(-1.0));
        assert_eq!(decode(DType::I32, &[0x8000, 0]), None);
        assert_eq!(decode(DType::I32, &[0xFFFE, 0x7960]), Some(-100000.0));
        assert_eq!(decode(DType::U32, &[1]), None);
    }

    fn counters() -> Vec<Tag> {
        let mut c = tag(1, 4, 0, "u32");
        c.kind = "counter".into();
        let mut d = tag(2, 4, 2, "u32");
        d.kind = "daily".into();
        vec![c, d, tag(3, 4, 4, "u16")]
    }

    fn run(f: &mut Filter, tags: &[Tag], v: Vec<(i32, f64)>) -> Vec<(i32, f64)> {
        let mut v = v;
        f.apply(tags, &mut v);
        v
    }

    #[test]
    fn counter_backwards_skipped() {
        let tags = counters();
        let mut f = Filter::new();
        assert_eq!(run(&mut f, &tags, vec![(1, 100.0)]), vec![(1, 100.0)]);
        assert_eq!(run(&mut f, &tags, vec![(1, 100.1)]), vec![(1, 100.1)]);
        // Glitch to 0 is skipped, other tags still pass (daily may go down freely).
        assert_eq!(
            run(&mut f, &tags, vec![(1, 0.0), (2, 0.0), (3, 5.0)]),
            vec![(2, 0.0), (3, 5.0)]
        );
        // Back to normal: accepted, glitch forgotten.
        assert_eq!(run(&mut f, &tags, vec![(1, 100.2)]), vec![(1, 100.2)]);
        // Same value / float noise is fine.
        assert_eq!(
            run(&mut f, &tags, vec![(1, 100.2 - 1e-9)]),
            vec![(1, 100.2 - 1e-9)]
        );
    }

    #[test]
    fn counter_genuine_reset_accepted_after_confirmation() {
        let tags = counters();
        let mut f = Filter::new();
        run(&mut f, &tags, vec![(1, 5000.0)]);
        let mut accepted = Vec::new();
        for v in [0.0, 0.1, 0.1, 0.2] {
            accepted.extend(run(&mut f, &tags, vec![(1, v)]));
        }
        assert_eq!(accepted, vec![(1, 0.1), (1, 0.2)]);
        // Continues monotonically from the new baseline.
        assert_eq!(run(&mut f, &tags, vec![(1, 0.3)]), vec![(1, 0.3)]);
        assert!(run(&mut f, &tags, vec![(1, 0.0)]).is_empty());
    }

    #[test]
    fn seeded_baseline_rejects_glitched_first_reading() {
        let tags = counters();
        let mut f = Filter::new();
        f.seed(1, 1000.0);
        assert!(run(&mut f, &tags, vec![(1, 3.0)]).is_empty());
        assert_eq!(run(&mut f, &tags, vec![(1, 1000.1)]), vec![(1, 1000.1)]);
        // Seeding never overrides a known value.
        f.seed(1, 5.0);
        assert!(run(&mut f, &tags, vec![(1, 999.0)]).is_empty());
    }

    #[test]
    fn non_finite_dropped() {
        let tags = counters();
        let mut f = Filter::new();
        assert_eq!(
            run(&mut f, &tags, vec![(3, f64::NAN), (3, 1.0)]),
            vec![(3, 1.0)]
        );
    }
}
