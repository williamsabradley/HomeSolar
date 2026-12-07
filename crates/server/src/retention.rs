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
    /// Last rollover that dropped data (or was run manually).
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
/// newest chunk of the tier.
async fn oldest_droppable(
    pool: &PgPool,
    t: &Tier,
    now: DateTime<Utc>,
) -> anyhow::Result<Option<(DateTime<Utc>, DateTime<Utc>)>> {
    let Some(keep) = t.spec.keep_days else {
        return Ok(None);
    };
    let cutoff = now - chrono::Duration::days(keep);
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

/// Bring every continuous aggregate up to date (to a day ago) before dropping anything, so source
/// chunks are never dropped before they are materialized. Finest first (hierarchical caggs).
/// A refresh only recomputes invalidated regions and regions past the watermark, so it never
/// replaces already-materialized history with a partial recomputation.
async fn materialize_caggs(pool: &PgPool, tiers: &[Tier], now: DateTime<Utc>) {
    let end = now - chrono::Duration::days(1);
    for t in tiers.iter().filter(|t| t.is_cagg) {
        let sql = format!(
            "CALL refresh_continuous_aggregate('{}', NULL, $1)",
            t.spec.name
        );
        if let Err(e) = sqlx::query(&sql).bind(end).execute(pool).await {
            tracing::warn!("rollover: refreshing {} failed: {e}", t.spec.name);
        }
    }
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

/// Check the database size against the cap and drop the oldest chunks if it is over.
/// `manual` runs always record a summary; the background job only records one when it dropped
/// something or the database is still over the cap.
pub async fn run(pool: &PgPool, max_db_gb: f64, manual: bool) -> anyhow::Result<RolloverSummary> {
    let _guard = ROLLOVER.lock().await;
    let now = Utc::now();
    let cap = (max_db_gb * GB) as i64;
    let target = (max_db_gb * GB * TARGET_FRACTION) as i64;
    let before = db_size(pool).await?;
    let mut size = before;
    let mut dropped: Vec<DroppedChunk> = Vec::new();

    if size > cap {
        let tiers = discover(pool).await?;
        materialize_caggs(pool, &tiers, now).await;
        // Pass 1: the regular tiers. Pass 2: last-resort tiers, only if still over the target.
        for last_resort in [false, true] {
            for t in tiers.iter().filter(|t| t.spec.last_resort == last_resort) {
                let mut n = 0usize;
                let mut newest_end: Option<DateTime<Utc>> = None;
                while size > target {
                    let Some((start, end)) = oldest_droppable(pool, t, now).await? else {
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
                    n += 1;
                    newest_end = Some(end);
                    size = db_size(pool).await?;
                }
                if let Some(end) = newest_end {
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
        }
    }

    let still_over_cap = size > cap;
    let message = if before <= cap {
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
            if dropped.len() == 1 { "" } else { "s" },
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
    if manual || !summary.dropped_chunks.is_empty() || still_over_cap {
        st.last_rollover = Some(summary.clone());
    }
    settings::set(pool, STORAGE_STATUS, &st).await?;
    Ok(summary)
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
        loop {
            tick.tick().await;
            let res = async {
                let cap = cap_gb(&pool, fallback_gb).await?;
                run(&pool, cap, false).await
            }
            .await;
            if let Err(e) = res {
                tracing::warn!("rollover failed: {e:#}");
            }
        }
    });
}
