//! Unit 11 (virtual/derived tags). Evaluates each virtual tag's `expression` (see
//! [`common::expr`]) against the current poll's values, referenced by tag key, and returns
//! (tag_id, value) pairs that are stored as ordinary samples (so they flow into every tier).
//!
//! - Virtual tags may reference other virtual tags; they are evaluated in dependency order.
//!   Tags in (or depending on) a reference cycle are skipped, as are tags whose expression does
//!   not parse. Each problem is logged once per (tag, expression).
//! - A tag whose expression fails to evaluate this poll (missing input, NaN/inf result) gets no
//!   sample for this poll.
//! - The `scale` column is ignored for virtual tags: the expression is the whole formula.
//! - `integral(x)`, `delta(x)` and `prev(x)` keep per-tag state in memory, keyed by
//!   (tag id, expression); editing the expression resets it (except from one pure `integral(x)`
//!   to another, which keeps the total). A `counter` tag whose whole expression is `integral(x)`
//!   resumes from its last stored value after a restart (see [`Evaluator::restore`]).
//! - `avg_today(x)` resets at local midnight (the collector's `TZ`). A tag whose whole
//!   expression is `avg_today(x)` resumes today's average after a restart, weighting its last
//!   stored value by the time since midnight (see [`Evaluator::restore_at`]).
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use common::expr::{local_day, secs_since_local_midnight, Expr, SlotState};
use common::registers::Tag;

struct Compiled {
    expression: String,
    expr: Result<Expr, String>,
    state: Vec<SlotState>,
}

pub struct Evaluator {
    compiled: HashMap<i32, Compiled>,
    /// Last stored value (and its time, when known) per virtual tag (from `tag_latest`),
    /// consumed when a pure `integral(...)` or `avg_today(...)` tag is first compiled.
    restored: HashMap<i32, (f64, Option<DateTime<Utc>>)>,
    /// Timezone of `avg_today`'s midnight reset.
    tz: chrono_tz::Tz,
    /// (tag id, expression) pairs already warned about.
    warned: HashSet<(i32, String)>,
}

impl Default for Evaluator {
    fn default() -> Self {
        Self {
            compiled: HashMap::new(),
            restored: HashMap::new(),
            warned: HashSet::new(),
            tz: chrono_tz::UTC,
        }
    }
}

impl Evaluator {
    pub fn new() -> Self {
        Self::default()
    }

    /// An evaluator whose `avg_today` resets at midnight in `tz`.
    pub fn with_timezone(tz: chrono_tz::Tz) -> Self {
        Self {
            tz,
            ..Self::default()
        }
    }

    /// Seed integral accumulators from the last stored values `(tag_id, value)`.
    pub fn restore(&mut self, latest: impl IntoIterator<Item = (i32, f64)>) {
        self.restore_at(latest.into_iter().map(|(id, v)| (id, None, v)));
    }

    /// Like [`Evaluator::restore`], with each value's timestamp, which also lets a pure
    /// `avg_today(x)` tag stored earlier today continue its average.
    pub fn restore_at(
        &mut self,
        latest: impl IntoIterator<Item = (i32, Option<DateTime<Utc>>, f64)>,
    ) {
        self.restored
            .extend(latest.into_iter().map(|(id, ts, v)| (id, (v, ts))));
    }

    fn warn_once(&mut self, t: &Tag, msg: &str) {
        let expr = t.expression.clone().unwrap_or_default();
        if self.warned.insert((t.id, expr.clone())) {
            tracing::warn!(tag = %t.key, expression = %expr, "virtual tag skipped: {msg}");
        }
    }

    /// Get (compiling or recompiling when the expression changed) the parsed expression.
    fn compile(&mut self, t: &Tag, now: DateTime<Utc>) {
        let src = t.expression.clone().unwrap_or_default();
        if self
            .compiled
            .get(&t.id)
            .is_some_and(|c| c.expression == src)
        {
            return;
        }
        let expr = Expr::parse(&src).map_err(|e| e.to_string());
        // Total of the previous expression when it was a pure integral too: the stored series
        // is a counter, so keep it continuous when its formula is edited.
        let carried = self.compiled.get(&t.id).and_then(|c| match &c.expr {
            Ok(e) if e.is_pure_integral() => c.state.first().map(|s| s.acc),
            _ => None,
        });
        let state = match &expr {
            Ok(e) => {
                let mut s = vec![SlotState::default(); e.slots.len()];
                if e.is_pure_integral() {
                    // A restored value is used for the first compile after start only.
                    // Restore only into counters: a gauge's last value is not a stored total.
                    let restored = (t.kind == "counter")
                        .then(|| self.restored.get(&t.id).map(|r| r.0))
                        .flatten();
                    if let Some(v) = carried.or(restored) {
                        s[0] = SlotState::with_acc(v);
                    }
                } else if e.is_pure_day_avg() {
                    // Today's stored average resumes, weighted by the time it covered.
                    if let Some(&(v, Some(ts))) = self.restored.get(&t.id) {
                        let day = local_day(ts, self.tz);
                        if day == local_day(now, self.tz) {
                            s[0] =
                                SlotState::with_avg(day, v, secs_since_local_midnight(ts, self.tz));
                        }
                    }
                }
                s
            }
            Err(_) => Vec::new(),
        };
        self.restored.remove(&t.id);
        self.compiled.insert(
            t.id,
            Compiled {
                expression: src,
                expr,
                state,
            },
        );
    }

    /// Evaluate `virtual_tags` for a poll at `ts` whose (non-virtual) values are `values`
    /// (`tags` maps ids to keys). Returns the derived (tag_id, value) pairs.
    pub fn evaluate(
        &mut self,
        ts: DateTime<Utc>,
        virtual_tags: &[Tag],
        tags: &[Tag],
        values: &[(i32, f64)],
    ) -> Vec<(i32, f64)> {
        let key_of: HashMap<i32, &str> = tags.iter().map(|t| (t.id, t.key.as_str())).collect();
        let mut vars: HashMap<String, f64> = values
            .iter()
            .filter_map(|(id, v)| key_of.get(id).map(|k| (k.to_string(), *v)))
            .collect();

        // State of disabled tags is kept (a re-enabled integral continues its total); deleted
        // tags leave a few bytes behind until restart.
        for t in virtual_tags {
            self.compile(t, ts);
        }
        let mut order = Vec::new();
        let mut skipped = Vec::new();
        {
            let parsed: Vec<(&Tag, &Expr)> = virtual_tags
                .iter()
                .filter_map(|t| match &self.compiled[&t.id].expr {
                    Ok(e) => Some((t, e)),
                    Err(err) => {
                        skipped.push((t, format!("parse error: {err}")));
                        None
                    }
                })
                .collect();
            let (ok, cyclic) = dependency_order(&parsed);
            order.extend(ok);
            for t in cyclic {
                skipped.push((t, "reference cycle".to_string()));
            }
        }
        for (t, msg) in skipped {
            self.warn_once(t, &msg);
        }

        let t_s = ts.timestamp_millis() as f64 / 1000.0;
        let day = local_day(ts, self.tz);
        let mut out = Vec::with_capacity(order.len());
        for t in order {
            let c = self.compiled.get_mut(&t.id).expect("compiled above");
            let Ok(expr) = &c.expr else { continue };
            let get = |k: &str| vars.get(k).copied();
            let slot_out: Vec<Option<f64>> = c
                .state
                .iter_mut()
                .enumerate()
                .map(|(i, st)| {
                    let x = expr.eval_slot_arg(i, &get).ok();
                    st.step(expr.slots[i].func, t_s, day, x)
                })
                .collect();
            match expr.eval_slots(&get, &slot_out) {
                Ok(v) => {
                    vars.insert(t.key.clone(), v);
                    out.push((t.id, v));
                }
                Err(e) => tracing::debug!(tag = %t.key, "virtual tag not evaluated: {e}"),
            }
        }
        out
    }
}

/// Order virtual tags so each comes after the virtual tags it references (Kahn's algorithm).
/// Returns (evaluation order, tags in or depending on a cycle).
fn dependency_order<'a>(parsed: &[(&'a Tag, &Expr)]) -> (Vec<&'a Tag>, Vec<&'a Tag>) {
    let index: HashMap<&str, usize> = parsed
        .iter()
        .enumerate()
        .map(|(i, (t, _))| (t.key.as_str(), i))
        .collect();
    let mut indeg = vec![0usize; parsed.len()];
    let mut users: Vec<Vec<usize>> = vec![Vec::new(); parsed.len()];
    for (i, (_, e)) in parsed.iter().enumerate() {
        for r in e.refs() {
            if let Some(&j) = index.get(r.as_str()) {
                indeg[i] += 1;
                users[j].push(i);
            }
        }
    }
    let mut ready: Vec<usize> = (0..parsed.len()).filter(|&i| indeg[i] == 0).collect();
    ready.reverse();
    let mut order = Vec::new();
    while let Some(i) = ready.pop() {
        order.push(i);
        for &u in users[i].iter().rev() {
            indeg[u] -= 1;
            if indeg[u] == 0 {
                ready.push(u);
            }
        }
    }
    let done: HashSet<usize> = order.iter().copied().collect();
    let cyclic = (0..parsed.len())
        .filter(|i| !done.contains(i))
        .map(|i| parsed[i].0)
        .collect();
    (order.into_iter().map(|i| parsed[i].0).collect(), cyclic)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: i32, key: &str, expr: Option<&str>) -> Tag {
        Tag {
            id,
            key: key.into(),
            name: key.into(),
            grp: String::new(),
            address: 0,
            fc: 4,
            dtype: "u16".into(),
            scale: 1.0,
            unit: String::new(),
            kind: if expr.is_some_and(|e| e.starts_with("integral(")) {
                "counter"
            } else {
                "gauge"
            }
            .into(),
            enabled: true,
            verified: false,
            description: String::new(),
            source: if expr.is_some() { "virtual" } else { "modbus" }.into(),
            expression: expr.map(str::to_string),
        }
    }

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000 + s, 0).unwrap()
    }

    fn sorted(mut v: Vec<(i32, f64)>) -> Vec<(i32, f64)> {
        v.sort_by_key(|x| x.0);
        v
    }

    #[test]
    fn evaluates_in_dependency_order() {
        let tags = vec![tag(1, "pv_power", None), tag(2, "ac_power", None)];
        // 12 depends on 11, which depends on 10; listed in reverse.
        let virt = vec![
            tag(12, "c", Some("b + 1")),
            tag(11, "b", Some("a * 2")),
            tag(10, "a", Some("pv_power * 0.1")),
            tag(
                13,
                "eff",
                Some("if(pv_power > 50, 100 * ac_power / pv_power, 0)"),
            ),
        ];
        let mut ev = Evaluator::new();
        let out = ev.evaluate(at(0), &virt, &tags, &[(1, 2000.0), (2, 1900.0)]);
        assert_eq!(
            sorted(out),
            vec![(10, 200.0), (11, 400.0), (12, 401.0), (13, 95.0)]
        );
    }

    #[test]
    fn skips_cycles_bad_and_missing() {
        let tags = vec![tag(1, "pv_power", None)];
        let virt = vec![
            tag(10, "x", Some("y + 1")),
            tag(11, "y", Some("x + 1")),
            tag(12, "z", Some("x * 2")), // depends on a cycle
            tag(13, "selfref", Some("selfref + 1")),
            tag(14, "bad", Some("1 +")),
            tag(15, "missing", Some("nope * 2")),
            tag(16, "div", Some("1 / (pv_power - pv_power)")),
            tag(17, "ok", Some("pv_power / 2")),
        ];
        let mut ev = Evaluator::new();
        let out = ev.evaluate(at(0), &virt, &tags, &[(1, 10.0)]);
        assert_eq!(out, vec![(17, 5.0)]);
        // Warned once per (tag, expression).
        assert_eq!(ev.warned.len(), 5);
        ev.evaluate(at(5), &virt, &tags, &[(1, 10.0)]);
        assert_eq!(ev.warned.len(), 5);
    }

    #[test]
    fn avg_today_resets_and_resumes() {
        // 2023-11-14 00:00:00 UTC.
        let mid = |s: i64| DateTime::from_timestamp(1_699_920_000 + s, 0).unwrap();
        let tags = vec![tag(1, "cost", None)];
        let virt = vec![tag(20, "avg_cost", Some("avg_today(cost)"))];
        let mut ev = Evaluator::new();
        // Restart: 2.0 was stored at 01:00 today, so it stands for the first hour.
        ev.restore_at([(20, Some(mid(3600)), 2.0)]);
        assert_eq!(
            ev.evaluate(mid(3600), &virt, &tags, &[(1, 4.0)]),
            vec![(20, 2.0)]
        );
        // Another hour at 4: (2 * 3600 + 4 * 3600) / 7200.
        assert_eq!(
            ev.evaluate(mid(7200), &virt, &tags, &[(1, 4.0)]),
            vec![(20, 3.0)]
        );
        // Midnight resets to the first sample of the new day.
        assert_eq!(
            ev.evaluate(mid(86_410), &virt, &tags, &[(1, 9.0)]),
            vec![(20, 9.0)]
        );
        // A value stored on an earlier day is not resumed.
        let mut ev = Evaluator::new();
        ev.restore_at([(20, Some(mid(3600)), 2.0)]);
        assert_eq!(
            ev.evaluate(mid(90_000), &virt, &tags, &[(1, 5.0)]),
            vec![(20, 5.0)]
        );
        // Midnight is local: 15:50 -> 16:01:40 UTC crosses midnight in Perth (UTC+8) only.
        let mut ev = Evaluator::with_timezone(chrono_tz::Australia::Perth);
        ev.evaluate(mid(57_000), &virt, &tags, &[(1, 1.0)]);
        assert_eq!(
            ev.evaluate(mid(57_700), &virt, &tags, &[(1, 3.0)]),
            vec![(20, 3.0)]
        );
        let mut ev = Evaluator::new();
        ev.evaluate(mid(57_000), &virt, &tags, &[(1, 1.0)]);
        assert_eq!(
            ev.evaluate(mid(57_700), &virt, &tags, &[(1, 3.0)]),
            vec![(20, 2.0)]
        );
    }

    #[test]
    fn integral_delta_prev() {
        let tags = vec![tag(1, "load_power", None)];
        let virt = vec![
            tag(10, "load_kwh", Some("integral(load_power)")),
            tag(11, "load_delta", Some("delta(load_power)")),
            tag(12, "load_prev", Some("prev(load_power)")),
        ];
        let mut ev = Evaluator::new();
        ev.restore([(10, 100.0)]);
        let o = ev.evaluate(at(0), &virt, &tags, &[(1, 1000.0)]);
        // First poll: integral resumes at the restored total; delta/prev have nothing yet.
        assert_eq!(o, vec![(10, 100.0)]);
        let o = sorted(ev.evaluate(at(3600), &virt, &tags, &[(1, 3000.0)]));
        assert_eq!(o, vec![(10, 102.0), (11, 2000.0), (12, 1000.0)]);
        // A poll without the input: integral still reports its total.
        let o = ev.evaluate(at(3605), &virt, &tags, &[]);
        assert_eq!(o, vec![(10, 102.0)]);

        // Disabling (absent from the list) keeps the state.
        ev.evaluate(at(3610), &[], &tags, &[(1, 1000.0)]);
        let o = ev.evaluate(at(3615), &virt[..1], &tags, &[]);
        assert_eq!(o, vec![(10, 102.0)]);
        // Editing one pure integral into another keeps the total.
        let virt2 = vec![tag(10, "load_kwh", Some("integral(load_power * 2)"))];
        let o = ev.evaluate(at(3620), &virt2, &tags, &[(1, 1000.0)]);
        assert_eq!(o, vec![(10, 102.0)]);
        // Any other change resets the state.
        let virt3 = vec![tag(10, "load_kwh", Some("integral(load_power) * 1"))];
        let o = ev.evaluate(at(3625), &virt3, &tags, &[(1, 1000.0)]);
        assert_eq!(o, vec![(10, 0.0)]);
    }

    #[test]
    fn virtual_referencing_stateful_virtual() {
        let tags = vec![tag(1, "p", None)];
        let virt = vec![
            tag(11, "wh", Some("kwh * 1000")),
            tag(10, "kwh", Some("integral(p)")),
        ];
        let mut ev = Evaluator::new();
        ev.evaluate(at(0), &virt, &tags, &[(1, 1000.0)]);
        let o = sorted(ev.evaluate(at(36), &virt, &tags, &[(1, 1000.0)]));
        assert_eq!(o, vec![(10, 0.01), (11, 10.0)]);
    }
}
