//! Unit 3: resolution tiers. Pure tier/bucket selection logic plus small DB helpers.
//!
//! Tiers: `raw` (the `samples` hypertable) and the continuous aggregates `samples_1m`,
//! `samples_15m`, `samples_1h`, `samples_1d` (see `db/migrations/0103_tiers.sql`).
//!
//! Selection rule: with `needed = ceil(span / points)`, the automatic tier is the coarsest
//! tier whose bucket is <= `needed`. That tier is fine enough to deliver about `points`
//! points and is otherwise the cheapest to read. Its rows are then re-bucketed to a "nice"
//! bucket >= `needed`, so a response never has more than `points` points per series.
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;

const DAY: i64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Raw,
    M1,
    M15,
    H1,
    D1,
}

impl Tier {
    /// Finest to coarsest.
    pub const ALL: [Tier; 5] = [Tier::Raw, Tier::M1, Tier::M15, Tier::H1, Tier::D1];

    pub fn name(self) -> &'static str {
        match self {
            Tier::Raw => "raw",
            Tier::M1 => "1m",
            Tier::M15 => "15m",
            Tier::H1 => "1h",
            Tier::D1 => "1d",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        Tier::ALL.into_iter().find(|t| t.name() == s)
    }

    /// Native bucket width in seconds (0 for raw samples).
    pub fn bucket_s(self) -> i64 {
        match self {
            Tier::Raw => 0,
            Tier::M1 => 60,
            Tier::M15 => 900,
            Tier::H1 => 3600,
            Tier::D1 => DAY,
        }
    }

    /// Table/view holding this tier, and its time column.
    pub fn table(self) -> (&'static str, &'static str) {
        match self {
            Tier::Raw => ("samples", "ts"),
            Tier::M1 => ("samples_1m", "bucket"),
            Tier::M15 => ("samples_15m", "bucket"),
            Tier::H1 => ("samples_1h", "bucket"),
            Tier::D1 => ("samples_1d", "bucket"),
        }
    }
}

/// Bucket width (s) needed so that `span_s` touches at most `points` buckets, allowing for one
/// extra partially covered bucket because bucket edges rarely line up with `from`.
pub fn needed_bucket(span_s: i64, points: i64) -> i64 {
    let points = (points - 1).max(1);
    ((span_s.max(1) + points - 1) / points).max(1)
}

/// The coarsest tier whose native bucket is <= the needed bucket.
pub fn auto_tier(span_s: i64, points: i64) -> Tier {
    let needed = needed_bucket(span_s, points);
    Tier::ALL
        .into_iter()
        .rev()
        .find(|t| t.bucket_s() <= needed)
        .unwrap_or(Tier::Raw)
}

/// Round `needed_s` up to a human-friendly bucket that is a multiple of `min_s`
/// (the tier's native bucket; 0/1 for raw). Every step is a multiple of all smaller
/// tier buckets that it exceeds, so re-bucketing an aggregate never splits a source bucket.
pub fn nice_bucket(needed_s: i64, min_s: i64) -> i64 {
    const STEPS: [i64; 22] = [
        1,
        2,
        5,
        10,
        15,
        30,
        60,
        120,
        300,
        600,
        900,
        1800,
        3600,
        7200,
        10800,
        21600,
        43200,
        DAY,
        2 * DAY,
        7 * DAY,
        14 * DAY,
        30 * DAY,
    ];
    let min_s = min_s.max(1);
    let target = needed_s.max(min_s);
    let b = STEPS
        .into_iter()
        .find(|&s| s >= target)
        .unwrap_or_else(|| (target + DAY - 1) / DAY * DAY);
    (b + min_s - 1) / min_s * min_s
}

/// Chosen tier and output bucket for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub tier: Tier,
    pub bucket_s: i64,
}

/// Plan a query over `span_s` seconds with at most `points` points, optionally forcing a tier.
pub fn plan(span_s: i64, points: i64, forced: Option<Tier>) -> Plan {
    let tier = forced.unwrap_or_else(|| auto_tier(span_s, points));
    Plan {
        tier,
        bucket_s: nice_bucket(needed_bucket(span_s, points), tier.bucket_s()),
    }
}

/// Re-plan for a coarser tier (keeps the bucket a multiple of the new tier's bucket).
pub fn with_tier(p: Plan, tier: Tier) -> Plan {
    Plan {
        tier,
        bucket_s: nice_bucket(p.bucket_s, tier.bucket_s()),
    }
}

/// When the chosen tier does not hold data back to `from_ms` (e.g. raw chunks were dropped by
/// rollover, or an aggregate has not been materialized that far back), pick another tier that
/// does. `oldest` holds the oldest timestamp (ms) per tier (None = empty). Another tier only
/// counts as "older" when it starts at least one bucket (the larger of the two tiers' buckets)
/// before the chosen tier, so bucket-floor rounding of the same data never triggers a switch.
/// Preference: the nearest coarser tier, then the nearest finer tier, that covers `from`;
/// failing that, the tier reaching back furthest.
pub fn fallback_tier(chosen: Tier, from_ms: i64, oldest: &[(Tier, Option<i64>)]) -> Tier {
    let get = |t: Tier| oldest.iter().find(|(x, _)| *x == t).and_then(|(_, o)| *o);
    let others = || {
        oldest
            .iter()
            .filter(|(t, _)| *t != chosen)
            .filter_map(|(t, o)| o.map(|o| (*t, o)))
    };
    // Coarser tiers first (nearest first), then finer tiers (nearest first).
    let rank = |t: Tier| {
        if t > chosen {
            (0, t as i32 - chosen as i32)
        } else {
            (1, chosen as i32 - t as i32)
        }
    };
    let base = match get(chosen) {
        Some(b) if b <= from_ms => return chosen,
        Some(b) => b,
        // The chosen tier is empty: use the nearest tier that has anything.
        None => {
            return others()
                .min_by_key(|(t, _)| rank(*t))
                .map_or(chosen, |x| x.0)
        }
    };
    let older: Vec<(Tier, i64)> = others()
        .filter(|(t, o)| o + t.bucket_s().max(chosen.bucket_s()) * 1000 <= base)
        .collect();
    if let Some((t, _)) = older
        .iter()
        .filter(|(_, o)| *o <= from_ms)
        .min_by_key(|(t, _)| rank(*t))
    {
        return *t;
    }
    older
        .iter()
        .min_by_key(|(t, o)| (*o, rank(*t)))
        .map_or(chosen, |x| x.0)
}

/// Kinds whose bucket value is the last sample rather than the mean
/// (cumulative counters, daily totals and enumerated states).
pub fn uses_last(kind: &str) -> bool {
    matches!(kind, "counter" | "daily" | "state")
}

/// Extent of one tier, as returned by `GET /api/series/tiers`.
#[derive(Debug, Serialize)]
pub struct TierInfo {
    pub tier: &'static str,
    pub bucket_s: i64,
    /// Epoch ms, null when the tier is empty.
    pub oldest: Option<i64>,
    pub newest: Option<i64>,
}

/// Oldest timestamp (ms) in a tier, or None when empty.
pub async fn oldest(pool: &PgPool, tier: Tier) -> sqlx::Result<Option<i64>> {
    let (table, col) = tier.table();
    let v: Option<DateTime<Utc>> = sqlx::query_scalar(&format!("SELECT min({col}) FROM {table}"))
        .fetch_one(pool)
        .await?;
    Ok(v.map(|d| d.timestamp_millis()))
}

/// Oldest/newest for every tier.
pub async fn extents(pool: &PgPool) -> sqlx::Result<Vec<TierInfo>> {
    let mut out = Vec::with_capacity(Tier::ALL.len());
    for t in Tier::ALL {
        let (table, col) = t.table();
        let (o, n): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) =
            sqlx::query_as(&format!("SELECT min({col}), max({col}) FROM {table}"))
                .fetch_one(pool)
                .await?;
        out.push(TierInfo {
            tier: t.name(),
            bucket_s: t.bucket_s(),
            oldest: o.map(|d| d.timestamp_millis()),
            newest: n.map(|d| d.timestamp_millis()),
        });
    }
    Ok(out)
}

/// Re-materialize all aggregate tiers over `[from, to)` (None = unbounded), finest first.
/// Use after back-filling or rewriting raw samples (refresh policies only look back a few days).
/// Note: refreshing a window whose raw data has been dropped erases those aggregates.
pub async fn refresh_all(
    pool: &PgPool,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
) -> sqlx::Result<()> {
    for t in &Tier::ALL[1..] {
        let (table, _) = t.table();
        sqlx::query(&format!(
            "CALL refresh_continuous_aggregate('{table}', $1::timestamptz, $2::timestamptz)"
        ))
        .bind(from)
        .bind(to)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// Policy refresh windows only look back a few days, so samples that predate the aggregates
/// (an existing install upgraded to this schema) or that were back-filled further back than a
/// tier's materialized history would never be aggregated. For each tier (finest first), if its
/// source holds data older than the tier's oldest *materialized* bucket, materialize that gap.
/// Only ranges where the source still has data are refreshed, so rolled-out history is safe.
pub async fn catch_up(pool: &PgPool) -> anyhow::Result<()> {
    let mut prev = Tier::Raw;
    for t in Tier::ALL.into_iter().skip(1) {
        let src_min = if prev == Tier::Raw {
            oldest(pool, prev).await?
        } else {
            materialized_oldest(pool, prev).await?
        };
        let mat_min = materialized_oldest(pool, t).await?;
        let gap = match (src_min, mat_min) {
            (Some(s), Some(m)) if s + t.bucket_s() * 1000 <= m => Some((s, Some(m))),
            (Some(s), None) => Some((s, None)),
            _ => None,
        };
        if let Some((from, to)) = gap {
            // Refresh windows are rounded inward to whole buckets: align the start down so the
            // bucket holding the oldest source row is included (buckets are UTC/epoch aligned).
            let b = t.bucket_s() * 1000;
            let from = from.div_euclid(b) * b;
            let ms = DateTime::<Utc>::from_timestamp_millis;
            tracing::info!(tier = t.name(), "materializing older history");
            let (table, _) = t.table();
            sqlx::query(&format!(
                "CALL refresh_continuous_aggregate('{table}', $1::timestamptz, $2::timestamptz)"
            ))
            .bind(ms(from))
            .bind(to.and_then(ms))
            .execute(pool)
            .await?;
        }
        prev = t;
    }
    Ok(())
}

/// Oldest bucket (ms) actually materialized for an aggregate tier (ignores real-time rows).
async fn materialized_oldest(pool: &PgPool, tier: Tier) -> sqlx::Result<Option<i64>> {
    let (view, _) = tier.table();
    let mat: Option<(String, String)> = sqlx::query_as(
        "SELECT materialization_hypertable_schema::text, materialization_hypertable_name::text
         FROM timescaledb_information.continuous_aggregates WHERE view_name = $1",
    )
    .bind(view)
    .fetch_optional(pool)
    .await?;
    let Some((schema, table)) = mat else {
        return Ok(None);
    };
    let v: Option<DateTime<Utc>> =
        sqlx::query_scalar(&format!("SELECT min(bucket) FROM \"{schema}\".\"{table}\""))
            .fetch_one(pool)
            .await?;
    Ok(v.map(|d| d.timestamp_millis()))
}

/// Background job: run [`catch_up`] shortly after start and then hourly.
pub fn spawn_catch_up(pool: PgPool) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        loop {
            if let Err(e) = catch_up(&pool).await {
                tracing::warn!("tier catch-up failed: {e:#}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;

    #[test]
    fn parse_names() {
        for t in Tier::ALL {
            assert_eq!(Tier::parse(t.name()), Some(t));
        }
        assert_eq!(Tier::parse("5m"), None);
    }

    #[test]
    fn auto_tier_by_span() {
        assert_eq!(auto_tier(H, 1000), Tier::Raw);
        assert_eq!(auto_tier(24 * H, 1000), Tier::M1); // 87 s
        assert_eq!(auto_tier(7 * DAY, 1000), Tier::M1); // 605 s
        assert_eq!(auto_tier(30 * DAY, 1000), Tier::M15); // 2592 s
        assert_eq!(auto_tier(365 * DAY, 1000), Tier::H1); // 31536 s
        assert_eq!(auto_tier(10 * 365 * DAY, 1000), Tier::D1);
        assert_eq!(auto_tier(10 * 365 * DAY, 10_000), Tier::H1);
        assert_eq!(auto_tier(24 * H, 1440), Tier::M1);
        assert_eq!(auto_tier(24 * H, 2000), Tier::Raw);
    }

    #[test]
    fn buckets_are_nice_and_fit() {
        for span in [60, H, 6 * H, DAY, 7 * DAY, 30 * DAY, 365 * DAY, 3650 * DAY] {
            for points in [10, 200, 1000, 5000] {
                for forced in [None, Some(Tier::Raw), Some(Tier::M15), Some(Tier::D1)] {
                    let p = plan(span, points, forced);
                    assert!(p.bucket_s >= p.tier.bucket_s().max(1));
                    assert_eq!(p.bucket_s % p.tier.bucket_s().max(1), 0, "{p:?}");
                    // buckets touched by an arbitrarily aligned window
                    assert!(
                        span / p.bucket_s < points.max(2),
                        "{span} {points} {forced:?} {p:?}"
                    );
                }
            }
        }
        assert_eq!(nice_bucket(4, 0), 5);
        assert_eq!(nice_bucket(87, 60), 120);
        assert_eq!(nice_bucket(2592, 900), 3600);
        assert_eq!(nice_bucket(31536, 3600), 43200);
        assert_eq!(nice_bucket(40 * DAY, DAY), 40 * DAY);
        assert_eq!(nice_bucket(30, DAY), DAY);
    }

    #[test]
    fn forced_tier_coarser_than_needed() {
        let p = plan(H, 1000, Some(Tier::H1));
        assert_eq!(
            p,
            Plan {
                tier: Tier::H1,
                bucket_s: H
            }
        );
    }

    #[test]
    fn fallback_when_raw_dropped() {
        let from = 0;
        let o = |t, ms| (t, Some(ms));
        // Raw covers from: keep it.
        assert_eq!(
            fallback_tier(Tier::Raw, from, &[o(Tier::Raw, -5), o(Tier::M1, -60_000)]),
            Tier::Raw
        );
        // Same data, coarser floors only: keep raw.
        let base = 10 * DAY * 1000 + 1234;
        let floors = [
            o(Tier::Raw, base),
            o(Tier::M1, base - 1234),
            o(Tier::M15, base - 1234),
            o(Tier::H1, base - 1234),
            o(Tier::D1, base - 1234),
        ];
        assert_eq!(fallback_tier(Tier::Raw, from, &floors), Tier::Raw);
        // Raw dropped up to day 10, 1m up to day 5, 15m covers from: use 15m (finest covering).
        let dropped = [
            o(Tier::Raw, base),
            o(Tier::M1, 5 * DAY * 1000),
            o(Tier::M15, -DAY * 1000),
            o(Tier::H1, -2 * DAY * 1000),
            o(Tier::D1, -30 * DAY * 1000),
        ];
        assert_eq!(fallback_tier(Tier::Raw, from, &dropped), Tier::M15);
        // Nothing covers from: use the tier reaching back furthest.
        let partial = [
            o(Tier::Raw, base),
            o(Tier::M1, 5 * DAY * 1000),
            o(Tier::M15, 3 * DAY * 1000),
            (Tier::H1, None),
            (Tier::D1, None),
        ];
        assert_eq!(fallback_tier(Tier::Raw, from, &partial), Tier::M15);
        // Chosen tier empty: the finest coarser tier with data.
        assert_eq!(
            fallback_tier(Tier::M1, from, &[(Tier::M1, None), o(Tier::H1, 9)]),
            Tier::H1
        );
        assert_eq!(fallback_tier(Tier::M1, from, &[(Tier::M1, None)]), Tier::M1);
        // Aggregates not materialized that far back but raw still has it: use raw.
        let unmaterialized = [
            o(Tier::Raw, -60 * DAY * 1000),
            o(Tier::M1, 3 * DAY * 1000),
            o(Tier::M15, 3 * DAY * 1000),
            o(Tier::H1, 3 * DAY * 1000),
            o(Tier::D1, 3 * DAY * 1000),
        ];
        assert_eq!(fallback_tier(Tier::M1, from, &unmaterialized), Tier::Raw);
        // A covering coarser tier wins over a covering finer one.
        let both = [
            o(Tier::Raw, -60 * DAY * 1000),
            o(Tier::M1, 3 * DAY * 1000),
            o(Tier::M15, -DAY * 1000),
        ];
        assert_eq!(fallback_tier(Tier::M1, from, &both), Tier::M15);
    }

    #[test]
    fn kinds() {
        assert!(uses_last("counter") && uses_last("daily") && uses_last("state"));
        assert!(!uses_last("gauge"));
    }
}
