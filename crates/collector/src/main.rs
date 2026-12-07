//! HomeSolar collector: polls the Growatt inverter over Modbus TCP (or a simulator)
//! and writes samples into TimescaleDB.
mod modbus;
mod simulator;
mod virtuals;
mod writer;

use std::time::{Duration, Instant};

use common::registers::{Tag, TAG_COLUMNS};
use common::settings::{self, ModbusSettings};
use common::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    common::init_tracing();
    let cfg = Config::from_env();
    let pool = common::db::connect(&cfg.database_url, 4).await?;
    common::db::wait_for_schema(&pool).await?;

    let mut sim = simulator::Simulator::new(cfg.timezone);
    let mut client: Option<modbus::Client> = None;
    let mut client_cfg: Option<(String, u16, u8)> = None;

    loop {
        let started = Instant::now();
        let ms: ModbusSettings =
            settings::get(&pool, settings::MODBUS)
                .await?
                .unwrap_or(ModbusSettings {
                    host: cfg.modbus_host.clone(),
                    port: cfg.modbus_port,
                    unit_id: cfg.modbus_unit_id,
                    poll_interval_s: cfg.poll_interval_s,
                    simulator: true,
                });
        let use_sim = cfg.simulator || ms.simulator || ms.host.is_empty();
        let all_tags: Vec<Tag> = sqlx::query_as(&format!(
            "SELECT {TAG_COLUMNS} FROM tags WHERE enabled ORDER BY fc, address"
        ))
        .fetch_all(&pool)
        .await?;
        let (virtual_tags, tags): (Vec<Tag>, Vec<Tag>) =
            all_tags.into_iter().partition(|t| t.is_virtual());

        let now = chrono::Utc::now();
        let (mut values, error) = if use_sim {
            (sim.step(now, &tags), None)
        } else {
            let want = (ms.host.clone(), ms.port, ms.unit_id);
            if client_cfg.as_ref() != Some(&want) {
                client = None;
                client_cfg = Some(want);
            }
            if client.is_none() {
                match modbus::Client::connect(&ms.host, ms.port, ms.unit_id).await {
                    Ok(c) => client = Some(c),
                    Err(e) => tracing::warn!("modbus connect failed: {e:#}"),
                }
            }
            match client.as_mut() {
                Some(c) => match c.read_tags(&tags).await {
                    Ok(v) => (v, None),
                    Err(e) => {
                        client = None;
                        (Vec::new(), Some(format!("{e:#}")))
                    }
                },
                None => (Vec::new(), Some("not connected".to_string())),
            }
        };

        // Derived/virtual tags computed from this poll's values (unit 11).
        values.extend(virtuals::evaluate(&virtual_tags, &tags, &values));

        if let Some(e) = &error {
            tracing::warn!("poll failed: {e}");
        }
        if let Err(e) = writer::write(&pool, now, &values).await {
            tracing::error!("db write failed: {e:#}");
        }
        let poll_ms = started.elapsed().as_millis() as u64;
        let _ = settings::set(
            &pool,
            settings::COLLECTOR_STATUS,
            &serde_json::json!({
                "connected": error.is_none(),
                "simulator": use_sim,
                "last_poll": now,
                "last_error": error,
                "poll_ms": poll_ms,
                "values": values.len(),
            }),
        )
        .await;

        let interval = Duration::from_secs_f64(ms.poll_interval_s.clamp(1.0, 3600.0));
        tokio::time::sleep(interval.saturating_sub(started.elapsed())).await;
    }
}
