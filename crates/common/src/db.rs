use std::time::Duration;

use anyhow::Context;
use sqlx::postgres::{PgPool, PgPoolOptions};

use crate::registers::RegisterFile;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../db/migrations");

/// Connect to Postgres, retrying for up to ~60 s while the DB container starts.
pub async fn connect(url: &str, max_connections: u32) -> anyhow::Result<PgPool> {
    let mut attempt = 0;
    loop {
        match PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_secs(10))
            .connect(url)
            .await
        {
            Ok(pool) => return Ok(pool),
            Err(e) if attempt < 30 => {
                attempt += 1;
                tracing::warn!("database not ready ({e}); retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e).context("connecting to database"),
        }
    }
}

/// Apply all pending migrations in `db/migrations`.
pub async fn migrate(pool: &PgPool) -> anyhow::Result<()> {
    MIGRATOR.run(pool).await.context("running migrations")
}

/// Wait until the server has migrated the schema (used by the collector).
pub async fn wait_for_schema(pool: &PgPool) -> anyhow::Result<()> {
    loop {
        let ok: Option<i64> = sqlx::query_scalar("SELECT count(*) FROM tags")
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
        if matches!(ok, Some(n) if n > 0) {
            return Ok(());
        }
        tracing::info!("waiting for schema/tags to be created by server");
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

/// Upsert registers.yaml into `tags` by key. Existing rows keep their `enabled` flag, and rows
/// edited in the UI (`user_modified`, migration 0102) are left untouched.
pub async fn seed_tags(pool: &PgPool, path: &str) -> anyhow::Result<usize> {
    let file = RegisterFile::load(path)?;
    let mut tx = pool.begin().await?;
    for r in &file.registers {
        sqlx::query(
            r#"INSERT INTO tags (key, name, grp, address, fc, dtype, scale, unit, kind, enabled, verified, description)
               VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
               ON CONFLICT (key) DO UPDATE SET name=EXCLUDED.name, grp=EXCLUDED.grp, address=EXCLUDED.address,
                 fc=EXCLUDED.fc, dtype=EXCLUDED.dtype, scale=EXCLUDED.scale, unit=EXCLUDED.unit, kind=EXCLUDED.kind,
                 verified=EXCLUDED.verified, description=EXCLUDED.description
               WHERE NOT tags.user_modified"#,
        )
        .bind(&r.key)
        .bind(&r.name)
        .bind(&r.grp)
        .bind(r.address as i32)
        .bind(r.fc as i16)
        .bind(r.dtype.as_str())
        .bind(r.scale)
        .bind(&r.unit)
        .bind(&r.kind)
        .bind(r.enabled)
        .bind(r.verified)
        .bind(&r.description)
        .execute(&mut *tx)
        .await?;
    }
    // Registers dropped from the catalog are disabled (not deleted, so their history stays
    // trendable). User-created/edited and virtual tags are left alone.
    let keys: Vec<&str> = file.registers.iter().map(|r| r.key.as_str()).collect();
    let retired = sqlx::query(
        "UPDATE tags SET enabled = false WHERE source = 'modbus' AND NOT user_modified AND enabled AND key <> ALL($1)",
    )
    .bind(&keys)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if retired > 0 {
        tracing::info!("disabled {retired} tags no longer in {path}");
    }
    tx.commit().await?;
    Ok(file.registers.len())
}
