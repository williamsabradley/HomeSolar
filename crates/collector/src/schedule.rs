//! Wall-clock aligned poll scheduling: with a 5 s interval samples land on :00, :05, :10 …
use chrono::{DateTime, TimeZone, Utc};
use std::time::Duration;

/// Clamp a configured poll interval (seconds) to a sane range and whole milliseconds.
pub fn interval(poll_interval_s: f64) -> Duration {
    let s = if poll_interval_s.is_finite() {
        poll_interval_s.clamp(1.0, 3600.0)
    } else {
        5.0
    };
    Duration::from_millis((s * 1000.0).round() as u64)
}

/// The first multiple of `interval` (counted from the Unix epoch) strictly after `now`.
pub fn next_tick(now: DateTime<Utc>, interval: Duration) -> DateTime<Utc> {
    let step = (interval.as_millis() as i64).max(1);
    let ms = now.timestamp_millis();
    let next = (ms.div_euclid(step) + 1) * step;
    Utc.timestamp_millis_opt(next).single().unwrap_or(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn aligns_to_interval_multiples() {
        let i = interval(5.0);
        assert_eq!(
            next_tick(t("2026-01-01T10:00:03.200Z"), i),
            t("2026-01-01T10:00:05Z")
        );
        // Exactly on a tick: the next one, never the same instant twice.
        assert_eq!(
            next_tick(t("2026-01-01T10:00:05Z"), i),
            t("2026-01-01T10:00:10Z")
        );
        assert_eq!(
            next_tick(t("2026-01-01T10:00:59.999Z"), interval(60.0)),
            t("2026-01-01T10:01:00Z")
        );
        assert_eq!(
            next_tick(t("2026-01-01T10:07:00Z"), interval(900.0)),
            t("2026-01-01T10:15:00Z")
        );
    }

    #[test]
    fn clamps_interval() {
        assert_eq!(interval(0.1), Duration::from_secs(1));
        assert_eq!(interval(1e9), Duration::from_secs(3600));
        assert_eq!(interval(f64::NAN), Duration::from_secs(5));
        assert_eq!(interval(2.5), Duration::from_millis(2500));
    }
}
