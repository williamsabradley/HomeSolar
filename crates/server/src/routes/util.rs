//! Shared helpers for route handlers.
use chrono::{DateTime, Duration, Utc};
use common::registers::{Tag, TAG_COLUMNS};
use sqlx::PgPool;

use crate::{AppError, AppResult};

/// Parse a time: RFC3339, epoch milliseconds, `now`, or `now-<n><unit>` with unit s|m|h|d|w|M|y.
pub fn parse_time(s: &str, now: DateTime<Utc>) -> AppResult<DateTime<Utc>> {
    let s = s.trim();
    if s == "now" {
        return Ok(now);
    }
    if let Some(rel) = s.strip_prefix("now-") {
        return Ok(now - parse_duration(rel)?);
    }
    if let Ok(ms) = s.parse::<i64>() {
        return DateTime::from_timestamp_millis(ms)
            .ok_or_else(|| AppError::BadRequest(format!("bad time {s}")));
    }
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .map_err(|_| AppError::BadRequest(format!("bad time {s:?}")))
}

/// Parse `<n><unit>` e.g. `24h`, `7d`, `3M`.
pub fn parse_duration(s: &str) -> AppResult<Duration> {
    let bad = || AppError::BadRequest(format!("bad duration {s:?}"));
    let split = s.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (n, unit) = s.split_at(split);
    let n: i64 = n.parse().map_err(|_| bad())?;
    Ok(match unit {
        "s" => Duration::seconds(n),
        "m" => Duration::minutes(n),
        "h" => Duration::hours(n),
        "d" => Duration::days(n),
        "w" => Duration::weeks(n),
        "M" => Duration::days(30 * n),
        "y" => Duration::days(365 * n),
        _ => return Err(bad()),
    })
}

/// Resolve a comma-separated list of tag ids and/or keys to tag rows (in the requested order).
pub async fn resolve_tags(pool: &PgPool, list: &str) -> AppResult<Vec<Tag>> {
    let items: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        return Err(AppError::BadRequest("no tags given".into()));
    }
    let all: Vec<Tag> = sqlx::query_as(&format!("SELECT {TAG_COLUMNS} FROM tags"))
        .fetch_all(pool)
        .await?;
    items
        .iter()
        .map(|it| {
            all.iter()
                .find(|t| t.key == *it || it.parse::<i32>().ok() == Some(t.id))
                .cloned()
                .ok_or_else(|| AppError::BadRequest(format!("unknown tag {it}")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        let now = DateTime::parse_from_rfc3339("2026-01-02T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(parse_time("now-1d", now).unwrap(), now - Duration::days(1));
        assert_eq!(parse_time("now", now).unwrap(), now);
        assert_eq!(parse_time("1767312000000", now).unwrap(), now);
        assert!(parse_time("garbage", now).is_err());
        assert!(parse_duration("5x").is_err());
    }
}
