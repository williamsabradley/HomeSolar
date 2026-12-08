//! HomeSolar collector: polls the Growatt inverter over Modbus TCP (or a simulator)
//! and writes samples into TimescaleDB.
//!
//! Polls are aligned to wall-clock multiples of the poll interval. Settings (`modbus` key) are
//! re-read every second while waiting, so a new host/port/unit/simulator takes effect at once.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chrono::{SubsecRound, Utc};
use collector::modbus::Options;
use collector::poller::{Poller, Target};
use collector::{requests, schedule, virtuals, writer};
use common::registers::{Tag, TAG_COLUMNS};
use common::settings::{self, ModbusSettings};
use common::Config;
use sqlx::PgPool;

static SETTINGS_WARNED: AtomicBool = AtomicBool::new(false);

/// Effective settings for the next poll.
#[derive(Debug, Clone, PartialEq)]
struct Live {
    target: Target,
    interval: Duration,
}

fn env_ms(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Read the `modbus` settings (falling back to env config, or to `prev` if the DB is
/// unreachable). Optional extra keys `request_delay_ms` and `timeout_ms` tune the connection;
/// otherwise env `MODBUS_REQUEST_DELAY_MS` (default 50) / `MODBUS_TIMEOUT_MS` (default 3000).
async fn load_live(pool: &PgPool, cfg: &Config, prev: Option<&Live>) -> Live {
    let raw: Option<serde_json::Value> = match settings::get(pool, settings::MODBUS).await {
        Ok(v) => v,
        Err(e) => {
            // Called every second while waiting: only warn once per outage.
            if prev.is_none() || !SETTINGS_WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!("reading modbus settings failed: {e:#}");
            }
            if let Some(p) = prev {
                return p.clone();
            }
            None
        }
    };
    if raw.is_some() {
        SETTINGS_WARNED.store(false, Ordering::Relaxed);
    }
    let parsed: Option<ModbusSettings> =
        match raw.as_ref().map(|v| serde_json::from_value(v.clone())) {
            Some(Ok(ms)) => Some(ms),
            Some(Err(e)) => {
                if !SETTINGS_WARNED.swap(true, Ordering::Relaxed) {
                    tracing::warn!("invalid modbus settings ({e}); keeping previous");
                }
                if let Some(p) = prev {
                    return p.clone();
                }
                None
            }
            None => None,
        };
    let ms = parsed.unwrap_or_else(|| ModbusSettings {
        host: cfg.modbus_host.clone(),
        port: cfg.modbus_port,
        unit_id: cfg.modbus_unit_id,
        poll_interval_s: cfg.poll_interval_s,
        simulator: true,
    });
    let extra = |k: &str, env: &str, default: u64| {
        raw.as_ref()
            .and_then(|v| v.get(k))
            .and_then(|v| v.as_u64())
            .unwrap_or_else(|| env_ms(env, default))
    };
    let opts = Options {
        request_delay: Duration::from_millis(
            extra("request_delay_ms", "MODBUS_REQUEST_DELAY_MS", 50).min(5000),
        ),
        timeout: Duration::from_millis(
            extra("timeout_ms", "MODBUS_TIMEOUT_MS", 3000).clamp(100, 60_000),
        ),
    };
    let simulator = cfg.simulator || ms.simulator || ms.host.trim().is_empty();
    Live {
        target: Target {
            simulator,
            host: ms.host.trim().to_string(),
            port: ms.port,
            unit_id: ms.unit_id,
            opts,
        },
        interval: schedule::interval(ms.poll_interval_s),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::init_tracing();
    let cfg = Config::from_env();
    let pool = common::db::connect(&cfg.database_url, 4).await?;
    common::db::wait_for_schema(&pool).await?;

    let mut poller = Poller::new(cfg.timezone);
    let mut virt = virtuals::Evaluator::with_timezone(cfg.timezone);
    // Continue counters from what is stored so lifetime totals stay monotonic across restarts.
    match sqlx::query_as::<_, (i32, String, String, chrono::DateTime<Utc>, f64)>(
        "SELECT t.id, t.key, t.kind, l.ts, l.value FROM tag_latest l JOIN tags t ON t.id = l.tag_id",
    )
    .fetch_all(&pool)
    .await
    {
        Ok(rows) => {
            virt.restore_at(rows.iter().map(|r| (r.0, Some(r.3), r.4)));
            poller.restore(&rows);
        }
        Err(e) => tracing::warn!("loading latest values failed: {e:#}"),
    }
    let mut live = load_live(&pool, &cfg, None).await;
    tracing::info!(?live, "collector started");
    if let Err(e) = requests::recover(&pool).await {
        tracing::warn!("recovering device requests failed: {e:#}");
    }

    'outer: loop {
        // Wait for the next aligned tick, watching for settings changes.
        let tick = schedule::next_tick(Utc::now(), live.interval);
        let mut ts = tick;
        loop {
            // On-demand device requests (unit 12) run here, between polls, over the poller's
            // own connection: the inverter's gateway accepts a single client.
            while Utc::now() < tick && requests::process_one(&pool, &mut poller, &live.target).await
            {
            }
            let now = Utc::now();
            let Ok(left) = (tick - now).to_std() else {
                break;
            };
            if left.is_zero() {
                break;
            }
            tokio::time::sleep(left.min(Duration::from_secs(1))).await;
            if Utc::now() >= tick {
                break;
            }
            let fresh = load_live(&pool, &cfg, Some(&live)).await;
            if fresh.target != live.target {
                // New connection settings: apply immediately (this one sample is off-grid).
                live = fresh;
                ts = Utc::now().trunc_subsecs(3);
                break;
            }
            if fresh.interval != live.interval {
                live = fresh;
                continue 'outer;
            }
        }
        let started = Instant::now();

        let all_tags: Vec<Tag> = match sqlx::query_as(&format!(
            "SELECT {TAG_COLUMNS} FROM tags WHERE enabled ORDER BY fc, address"
        ))
        .fetch_all(&pool)
        .await
        {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("loading tags failed: {e:#}");
                let status = serde_json::json!({
                    "connected": poller.connected(),
                    "simulator": live.target.simulator,
                    "last_poll": ts,
                    "last_error": format!("loading tags failed: {e}"),
                    "poll_ms": started.elapsed().as_millis() as u64,
                    "values": 0,
                    "errors": [],
                    "discarded": 0,
                    "reconnects": poller.reconnects,
                    "consecutive_failures": poller.consecutive_failures,
                });
                let _ = settings::set(&pool, settings::COLLECTOR_STATUS, &status).await;
                continue;
            }
        };
        let (virtual_tags, tags): (Vec<Tag>, Vec<Tag>) =
            all_tags.into_iter().partition(|t| t.is_virtual());

        let mut poll = poller.poll(&live.target, ts, &tags).await;
        if let Some(e) = &poll.error {
            // Avoid a warning every poll during an outage (the poller logs each connect).
            if poller.consecutive_failures <= 1 {
                tracing::warn!("poll failed: {e}");
            } else {
                tracing::debug!("poll failed: {e}");
            }
        } else {
            // Derived/virtual tags computed from this poll's values (unit 11).
            let derived = virt.evaluate(ts, &virtual_tags, &tags, &poll.values);
            poll.values.extend(derived);
            if let Err(e) = writer::write(&pool, ts, &poll.values).await {
                tracing::error!("db write failed: {e:#}");
                poll.error = Some(format!("db write failed: {e}"));
                poll.values.clear();
            }
        }
        let poll_ms = started.elapsed().as_millis() as u64;
        let status = serde_json::json!({
            "connected": poller.connected(),
            "simulator": live.target.simulator,
            "last_poll": ts,
            "last_error": poll.error,
            "poll_ms": poll_ms,
            "values": poll.values.len(),
            "errors": poll.errors,
            "discarded": poll.discarded,
            "reconnects": poller.reconnects,
            "consecutive_failures": poller.consecutive_failures,
        });
        if let Err(e) = settings::set(&pool, settings::COLLECTOR_STATUS, &status).await {
            tracing::error!("writing collector status failed: {e:#}");
        }
        live = load_live(&pool, &cfg, Some(&live)).await;
    }
}
