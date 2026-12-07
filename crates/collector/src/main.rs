//! HomeSolar collector: polls the Growatt inverter over Modbus TCP (or a simulator)
//! and writes samples into TimescaleDB.
//!
//! Polls are aligned to wall-clock multiples of the poll interval. Settings (`modbus` key) are
//! re-read every second while waiting, so a new host/port/unit/simulator takes effect at once.
use std::time::{Duration, Instant};

use chrono::Utc;
use collector::modbus::Options;
use collector::poller::{Poller, Target};
use collector::{schedule, virtuals, writer};
use common::registers::{Tag, TAG_COLUMNS};
use common::settings::{self, ModbusSettings};
use common::Config;
use sqlx::PgPool;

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
            tracing::warn!("reading modbus settings failed: {e:#}");
            if let Some(p) = prev {
                return p.clone();
            }
            None
        }
    };
    let ms: ModbusSettings = raw
        .as_ref()
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(|| ModbusSettings {
            host: cfg.modbus_host.clone(),
            port: cfg.modbus_port,
            unit_id: cfg.modbus_unit_id,
            poll_interval_s: cfg.poll_interval_s,
            simulator: cfg.simulator || cfg.modbus_host.is_empty(),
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
    let mut live = load_live(&pool, &cfg, None).await;
    tracing::info!(?live, "collector started");

    'outer: loop {
        // Wait for the next aligned tick, watching for settings changes.
        let tick = schedule::next_tick(Utc::now(), live.interval);
        let mut ts = tick;
        loop {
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
                // New connection settings: apply immediately.
                live = fresh;
                ts = Utc::now();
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
                continue;
            }
        };
        let (virtual_tags, tags): (Vec<Tag>, Vec<Tag>) =
            all_tags.into_iter().partition(|t| t.is_virtual());

        let mut poll = poller.poll(&live.target, ts, &tags).await;
        if let Some(e) = &poll.error {
            tracing::warn!("poll failed: {e}");
        } else {
            // Derived/virtual tags computed from this poll's values (unit 11).
            let derived = virtuals::evaluate(&virtual_tags, &tags, &poll.values);
            poll.values.extend(derived);
            if let Err(e) = writer::write(&pool, ts, &poll.values).await {
                tracing::error!("db write failed: {e:#}");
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
