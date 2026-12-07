//! Typed access to the `settings` key/value table.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sqlx::PgPool;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModbusSettings {
    pub host: String,
    pub port: u16,
    pub unit_id: u8,
    pub poll_interval_s: f64,
    /// When true the collector generates simulated data instead of polling the inverter.
    pub simulator: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StorageSettings {
    /// Maximum total database size (GB) before oldest data is rolled over.
    pub max_db_gb: f64,
}

pub const MODBUS: &str = "modbus";
pub const STORAGE: &str = "storage";
/// Written by the collector: {"connected": bool, "last_poll": ts, "last_error": str|null, "poll_ms": n}
pub const COLLECTOR_STATUS: &str = "collector_status";

pub async fn get<T: DeserializeOwned>(pool: &PgPool, key: &str) -> anyhow::Result<Option<T>> {
    let v: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(match v {
        Some(v) => Some(serde_json::from_value(v)?),
        None => None,
    })
}

pub async fn set<T: Serialize>(pool: &PgPool, key: &str, value: &T) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES ($1, $2, now())
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
    )
    .bind(key)
    .bind(serde_json::to_value(value)?)
    .execute(pool)
    .await?;
    Ok(())
}

/// Insert a default only if the key does not exist yet.
pub async fn set_default<T: Serialize>(pool: &PgPool, key: &str, value: &T) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING")
        .bind(key)
        .bind(serde_json::to_value(value)?)
        .execute(pool)
        .await?;
    Ok(())
}

/// Seed default settings from the environment config.
pub async fn seed_defaults(pool: &PgPool, cfg: &crate::Config) -> anyhow::Result<()> {
    set_default(
        pool,
        MODBUS,
        &ModbusSettings {
            host: cfg.modbus_host.clone(),
            port: cfg.modbus_port,
            unit_id: cfg.modbus_unit_id,
            poll_interval_s: cfg.poll_interval_s,
            simulator: cfg.simulator || cfg.modbus_host.is_empty(),
        },
    )
    .await?;
    set_default(
        pool,
        STORAGE,
        &StorageSettings {
            max_db_gb: cfg.max_db_gb,
        },
    )
    .await?;
    Ok(())
}
