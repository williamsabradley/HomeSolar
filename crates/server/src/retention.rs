//! Unit 4: size-based rollover of the time-series tiers.
//!
//! The raw hypertable `samples` and the continuous aggregates (`samples_1m`, `samples_15m`,
//! `samples_1h`, `samples_1d`, added by unit 3) are discovered at runtime, so this works with or
//! without the aggregates. When the database is larger than the configured cap, the oldest chunks
//! are dropped tier by tier (finest first, each with a minimum coverage that is always kept) until
//! the database is back under [`TARGET_FRACTION`] of the cap.
use std::time::Duration;

use chrono::{DateTime, Utc};
use common::settings::{self, StorageSettings};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgPool, Row};
use tokio::sync::Mutex;

/// After a rollover the database should be at most this fraction of the cap.
pub const TARGET_FRACTION: f64 = 0.95;
/// Settings key holding the last rollover summary.
pub const STORAGE_STATUS: &str = "storage_status";
const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Serialises rollovers (background job and manual runs) within this process.
static ROLLOVER: Mutex<()> = Mutex::const_new(());

/// One storage tier, in rollover priority order.
#[derive(Debug, Clone, Copy)]
pub struct TierSpec {
    /// Relation name: the hypertable or continuous-aggregate view.
    pub name: &'static str,
    pub tier: &'static str,
    /// Minimum coverage (days, counted back from now) that the automatic rollover never drops.
    /// `None` means the tier is never dropped automatically.
    pub keep_days: Option<i64>,
    /// Only dropped when the finer tiers could not bring the size under the target.
    pub last_resort: bool,
}

pub const TIERS: [TierSpec; 5] = [
    TierSpec {
        name: "samples",
        tier: "raw",
        keep_days: Some(4),
        last_resort: false,
    },
    TierSpec {
        name: "samples_1m",
        tier: "1m",
        keep_days: Some(14),
        last_resort: false,
    },
    TierSpec {
        name: "samples_15m",
        tier: "15m",
        keep_days: Some(90),
        last_resort: false,
    },
    // Coarse tiers: only dropped as a last resort. Keep windows are never shorter than the
    // continuous-aggregate refresh lookback (raw 3d, 1m 7d, 15m 30d, 1h 90d): dropping inside it
    // would make the next refresh wipe the aggregates built from that data.
    TierSpec {
        name: "samples_1h",
        tier: "1h",
        keep_days: Some(90),
        last_resort: true,
    },
    TierSpec {
        name: "samples_1d",
        tier: "1d",
        keep_days: None,
        last_resort: true,
    },
];

/// A tier that exists in this database.
#[derive(Debug, Clone)]
pub struct Tier {
    pub spec: TierSpec,
    /// Underlying hypertable (the materialization hypertable for a continuous aggregate).
    pub ht_schema: String,
    pub ht_name: String,
    /// Time dimension column of the hypertable.
    pub time_col: String,
    pub is_cagg: bool,
}

impl Tier {
    fn qualified(&self) -> String {
        format!(
            "{}.{}",
            quote_ident(&self.ht_schema),
            quote_ident(&self.ht_name)
        )
    }
}

fn quote_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Discover which tiers exist (raw hypertable and any of the known continuous aggregates).
pub async fn discover(pool: &PgPool) -> anyhow::Result<Vec<Tier>> {
    let rows = sqlx::query(
        r#"SELECT h.hypertable_name AS rel, h.hypertable_schema AS ht_schema,
                  h.hypertable_name AS ht_name, false AS is_cagg
             FROM timescaledb_information.hypertables h
            WHERE h.hypertable_schema = current_schema() AND h.hypertable_name = 'samples'
           UNION ALL
           SELECT c.view_name, c.materialization_hypertable_schema,
                  c.materialization_hypertable_name, true
             FROM timescaledb_information.continuous_aggregates c
            WHERE c.view_schema = current_schema()"#,
    )
    .fetch_all(pool)
    .await?;
    let mut out = Vec::new();
    for spec in TIERS {
        let Some(r) = rows.iter().find(|r| r.get::<String, _>("rel") == spec.name) else {
            continue;
        };
        let ht_schema: String = r.get("ht_schema");
        let ht_name: String = r.get("ht_name");
        let time_col: Option<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM timescaledb_information.dimensions
              WHERE hypertable_schema = $1 AND hypertable_name = $2 AND dimension_number = 1",
        )
        .bind(&ht_schema)
        .bind(&ht_name)
        .fetch_optional(pool)
        .await?;
        out.push(Tier {
            spec,
            time_col: time_col
                .unwrap_or_else(|| if r.get("is_cagg") { "bucket" } else { "ts" }.into()),
            ht_schema,
            ht_name,
            is_cagg: r.get("is_cagg"),
        });
    }
    Ok(out)
}

pub async fn db_size(pool: &PgPool) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT pg_database_size(current_database())")
            .fetch_one(pool)
            .await?,
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableInfo {
    pub name: String,
    pub tier: String,
    /// Total on-disk size including indexes, toast and compressed data.
    pub bytes: i64,
    /// Size of the compressed chunks (only when compression is in use).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressed_bytes: Option<i64>,
    /// Size those compressed chunks had before compression.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uncompressed_bytes: Option<i64>,
    pub chunks: i64,
    pub compressed_chunks: i64,
    pub oldest: Option<DateTime<Utc>>,
    pub newest: Option<DateTime<Utc>>,
    /// Minimum coverage the rollover always keeps (null = never dropped automatically).
    pub keep_days: Option<i64>,
}

/// Size and coverage per tier.
pub async fn table_info(pool: &PgPool, tiers: &[Tier]) -> anyhow::Result<Vec<TableInfo>> {
    let mut out = Vec::new();
    for t in tiers {
        let q = t.qualified();
        let bytes: Option<i64> = sqlx::query_scalar("SELECT hypertable_size($1::regclass)")
            .bind(&q)
            .fetch_one(pool)
            .await?;
        let (chunks, compressed_chunks): (i64, i64) = sqlx::query_as(
            "SELECT count(*), count(*) FILTER (WHERE is_compressed)
               FROM timescaledb_information.chunks
              WHERE hypertable_schema = $1 AND hypertable_name = $2",
        )
        .bind(&t.ht_schema)
        .bind(&t.ht_name)
        .fetch_one(pool)
        .await?;
        let (mut compressed_bytes, mut uncompressed_bytes) = (None, None);
        if compressed_chunks > 0 {
            let r: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
                "SELECT sum(after_compression_total_bytes)::int8, sum(before_compression_total_bytes)::int8
                   FROM hypertable_compression_stats($1::regclass)",
            )
            .bind(&q)
            .fetch_optional(pool)
            .await
            .unwrap_or(None);
            if let Some((after, before)) = r {
                compressed_bytes = after;
                uncompressed_bytes = before;
            }
        }
        let col = quote_ident(&t.time_col);
        let (oldest, newest): (Option<DateTime<Utc>>, Option<DateTime<Utc>>) =
            sqlx::query_as(&format!("SELECT min({col}), max({col}) FROM {q}"))
                .fetch_one(pool)
                .await?;
        out.push(TableInfo {
            name: t.spec.name.into(),
            tier: t.spec.tier.into(),
            bytes: bytes.unwrap_or(0),
            compressed_bytes,
            uncompressed_bytes,
            chunks,
            compressed_chunks,
            oldest,
            newest,
            keep_days: t.spec.keep_days,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DroppedChunk {
    pub table: String,
    pub range_start: DateTime<Utc>,
    pub range_end: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RolloverSummary {
    pub ts: DateTime<Utc>,
    pub max_db_gb: f64,
    pub before_bytes: i64,
    pub after_bytes: i64,
    pub dropped_chunks: Vec<DroppedChunk>,
    /// True when the database is still above the cap after the rollover.
    pub still_over_cap: bool,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageStatus {
    /// Last time the size was checked by the job or a manual run.
    pub last_check: Option<DateTime<Utc>>,
    /// Outcome of the last check (e.g. "nothing to drop", "still over the cap").
    #[serde(default)]
    pub last_message: Option<String>,
    /// The database was still over the cap after the last check.
    #[serde(default)]
    pub over_cap: bool,
    /// Last rollover that dropped data.
    pub last_rollover: Option<RolloverSummary>,
}

pub async fn status(pool: &PgPool) -> anyhow::Result<StorageStatus> {
    Ok(settings::get(pool, STORAGE_STATUS)
        .await
        .ok()
        .flatten()
        .unwrap_or_default())
}

pub async fn cap_gb(pool: &PgPool, fallback: f64) -> anyhow::Result<f64> {
    Ok(settings::get::<StorageSettings>(pool, settings::STORAGE)
        .await?
        .map(|s| s.max_db_gb)
        .unwrap_or(fallback))
}

/// Oldest droppable chunk of a tier: entirely older than the tier's keep window and never the
/// newest chunk of the tier, and not newer than `materialized_until` (how far every coarser
/// aggregate has been materialized, so nothing is dropped before it has been rolled up).
async fn oldest_droppable(
    pool: &PgPool,
    t: &Tier,
    now: DateTime<Utc>,
    materialized_until: Option<DateTime<Utc>>,
) -> anyhow::Result<Option<(DateTime<Utc>, DateTime<Utc>)>> {
    let Some(keep) = t.spec.keep_days else {
        return Ok(None);
    };
    let mut cutoff = now - chrono::Duration::days(keep);
    if let Some(m) = materialized_until {
        cutoff = cutoff.min(m);
    }
    Ok(sqlx::query_as(
        "SELECT range_start, range_end FROM timescaledb_information.chunks
          WHERE hypertable_schema = $1 AND hypertable_name = $2 AND range_end <= $3
            AND range_end < (SELECT max(range_end) FROM timescaledb_information.chunks
                              WHERE hypertable_schema = $1 AND hypertable_name = $2)
          ORDER BY range_start LIMIT 1",
    )
    .bind(&t.ht_schema)
    .bind(&t.ht_name)
    .bind(cutoff)
    .fetch_optional(pool)
    .await?)
}

/// Days back from now where every tier still holds its source data (the smallest keep window is
/// 4 days), so refreshing from here never recomputes a range whose source was already dropped.
/// `drop_chunks` invalidates the dropped range in the aggregates, so a refresh reaching back into
/// it would replace the aggregate rows with nothing.
const REFRESH_LOOKBACK_DAYS: i64 = 3;

/// Bring the continuous aggregates up to date (to a day ago) before dropping anything, finest
/// first (they are hierarchical). Older ranges are left to unit 3's refresh policies; the
/// `materialized_until` guard covers aggregates that have fallen behind.
async fn materialize_caggs(
    pool: &PgPool,
    tiers: &[Tier],
    now: DateTime<Utc>,
) -> anyhow::Result<()> {
    let start = now - chrono::Duration::days(REFRESH_LOOKBACK_DAYS);
    let end = now - chrono::Duration::days(1);
    for t in tiers.iter().filter(|t| t.is_cagg) {
        let sql = format!(
            "CALL refresh_continuous_aggregate('{}', $1, $2)",
            t.spec.name
        );
        sqlx::query(&sql)
            .bind(start)
            .bind(end)
            .execute(pool)
            .await
            .map_err(|e| anyhow::anyhow!("refreshing {} failed: {e}", t.spec.name))?;
    }
    Ok(())
}

/// Newest materialized time of an aggregate (None when it holds no data).
async fn newest_materialized(pool: &PgPool, t: &Tier) -> anyhow::Result<Option<DateTime<Utc>>> {
    let col = quote_ident(&t.time_col);
    Ok(
        sqlx::query_scalar(&format!("SELECT max({col}) FROM {}", t.qualified()))
            .fetch_one(pool)
            .await?,
    )
}

async fn log_event(pool: &PgPool, severity: &str, message: &str, data: serde_json::Value) {
    if let Err(e) = sqlx::query(
        "INSERT INTO events (severity, source, message, data) VALUES ($1, 'system', $2, $3)",
    )
    .bind(severity)
    .bind(message)
    .bind(data)
    .execute(pool)
    .await
    {
        tracing::warn!("rollover: writing event failed: {e}");
    }
}

/// Drop chunks tier by tier until `*size` is under `target`. Every dropped chunk is pushed to
/// `dropped` as soon as it is gone, so the caller can record them even if a later step fails.
async fn drop_until(
    pool: &PgPool,
    tiers: &[Tier],
    now: DateTime<Utc>,
    target: i64,
    size: &mut i64,
    dropped: &mut Vec<DroppedChunk>,
) -> anyhow::Result<()> {
    materialize_caggs(pool, tiers, now).await?;
    // Newest materialized time per aggregate (outer None for the raw table).
    let mut newest = Vec::with_capacity(tiers.len());
    for t in tiers {
        newest.push(if t.is_cagg {
            Some(newest_materialized(pool, t).await?)
        } else {
            None
        });
    }
    // Pass 1: the regular tiers. Pass 2: last-resort tiers, only if still over the target.
    for last_resort in [false, true] {
        for (i, t) in tiers.iter().enumerate() {
            if t.spec.last_resort != last_resort {
                continue;
            }
            // A tier's data may only go once every coarser aggregate has rolled it up.
            let coarser: Vec<Option<DateTime<Utc>>> =
                newest[i + 1..].iter().flatten().copied().collect();
            if coarser.iter().any(|m| m.is_none()) {
                tracing::warn!(
                    "rollover: not dropping {} (an aggregate built from it is empty)",
                    t.spec.name
                );
                continue;
            }
            let materialized_until = coarser.into_iter().flatten().min();
            while *size > target {
                let Some((start, end)) = oldest_droppable(pool, t, now, materialized_until).await?
                else {
                    break;
                };
                // Drops exactly this chunk: it is the oldest, so nothing else ends before it.
                sqlx::query(&format!(
                    "SELECT drop_chunks('{}', older_than => $1::timestamptz)",
                    t.spec.name
                ))
                .bind(end)
                .execute(pool)
                .await?;
                dropped.push(DroppedChunk {
                    table: t.spec.name.into(),
                    range_start: start,
                    range_end: end,
                });
                *size = db_size(pool).await?;
            }
        }
    }
    Ok(())
}

/// Write one event per table that lost chunks.
async fn log_drops(pool: &PgPool, tiers: &[Tier], dropped: &[DroppedChunk]) {
    for t in tiers {
        let mine: Vec<&DroppedChunk> = dropped.iter().filter(|d| d.table == t.spec.name).collect();
        let Some(end) = mine.iter().map(|d| d.range_end).max() else {
            continue;
        };
        let n = mine.len();
        let label = if t.is_cagg {
            format!("{} aggregate", t.spec.tier)
        } else {
            "raw".into()
        };
        let msg = format!(
            "Rollover dropped {n} {label} chunk{} before {}",
            if n == 1 { "" } else { "s" },
            end.format("%Y-%m-%d %H:%M UTC")
        );
        tracing::info!("{msg}");
        log_event(
            pool,
            "info",
            &msg,
            json!({"table": t.spec.name, "chunks": n, "before": end}),
        )
        .await;
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// Check the database size against the cap and drop the oldest chunks if it is over.
/// Every run updates `last_check`/`last_message`/`over_cap` in the stored status;
/// `last_rollover` only changes when something was dropped.
pub async fn run(pool: &PgPool, max_db_gb: f64) -> anyhow::Result<RolloverSummary> {
    let _guard = ROLLOVER.lock().await;
    let now = Utc::now();
    let cap = (max_db_gb * GB) as i64;
    let target = (max_db_gb * GB * TARGET_FRACTION) as i64;
    let before = db_size(pool).await?;
    let mut size = before;
    let mut dropped: Vec<DroppedChunk> = Vec::new();
    let mut failure: Option<anyhow::Error> = None;

    if size > cap {
        let tiers = discover(pool).await?;
        if let Err(e) = drop_until(pool, &tiers, now, target, &mut size, &mut dropped).await {
            failure = Some(e);
            size = db_size(pool).await.unwrap_or(size);
        }
        log_drops(pool, &tiers, &dropped).await;
    }

    let still_over_cap = size > cap;
    let message = if let Some(e) = &failure {
        let msg = format!(
            "Rollover failed after dropping {} chunk{}: {e:#}",
            dropped.len(),
            plural(dropped.len())
        );
        tracing::warn!("{msg}");
        log_event(
            pool,
            "warning",
            &msg,
            json!({"bytes": size, "max_db_gb": max_db_gb}),
        )
        .await;
        msg
    } else if before <= cap {
        format!(
            "Database is {} of the {} cap; nothing to drop",
            fmt_bytes(before),
            fmt_gb(max_db_gb)
        )
    } else if still_over_cap {
        let msg = format!(
            "Database is still {} after rollover, over the {} cap. Remaining data is within the \
             minimum retention windows (or the 1d tier, which is kept forever); raise the cap.",
            fmt_bytes(size),
            fmt_gb(max_db_gb)
        );
        tracing::warn!("{msg}");
        log_event(
            pool,
            "warning",
            &msg,
            json!({"bytes": size, "max_db_gb": max_db_gb}),
        )
        .await;
        msg
    } else {
        format!(
            "Dropped {} chunk{}; {} → {}",
            dropped.len(),
            plural(dropped.len()),
            fmt_bytes(before),
            fmt_bytes(size)
        )
    };
    let summary = RolloverSummary {
        ts: now,
        max_db_gb,
        before_bytes: before,
        after_bytes: size,
        dropped_chunks: dropped,
        still_over_cap,
        message,
    };
    let mut st = status(pool).await?;
    st.last_check = Some(now);
    st.last_message = Some(summary.message.clone());
    st.over_cap = still_over_cap;
    if !summary.dropped_chunks.is_empty() {
        st.last_rollover = Some(summary.clone());
    }
    settings::set(pool, STORAGE_STATUS, &st).await?;
    match failure {
        Some(e) => Err(e),
        None => Ok(summary),
    }
}

fn fmt_gb(gb: f64) -> String {
    format!("{gb} GB")
}

fn fmt_bytes(b: i64) -> String {
    let b = b as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    }
}

/// Background job: first check ~1 min after start, then every 10 min.
pub fn spawn(pool: PgPool, fallback_gb: f64) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let res = async {
                let cap = cap_gb(&pool, fallback_gb).await?;
                run(&pool, cap).await
            }
            .await;
            if let Err(e) = res {
                tracing::warn!("rollover failed: {e:#}");
            }
        }
    });
}
