use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// Insert one poll's values into `samples` and upsert `tag_latest`.
pub async fn write(pool: &PgPool, ts: DateTime<Utc>, values: &[(i32, f64)]) -> anyhow::Result<()> {
    if values.is_empty() {
        return Ok(());
    }
    let ids: Vec<i32> = values.iter().map(|v| v.0).collect();
    let vals: Vec<f64> = values.iter().map(|v| v.1).collect();
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO samples (ts, tag_id, value) SELECT $1, * FROM UNNEST($2::int[], $3::float8[])",
    )
    .bind(ts)
    .bind(&ids)
    .bind(&vals)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO tag_latest (tag_id, ts, value) SELECT * FROM UNNEST($2::int[], ARRAY_FILL($1::timestamptz, ARRAY[cardinality($2::int[])]), $3::float8[])
         ON CONFLICT (tag_id) DO UPDATE SET ts = EXCLUDED.ts, value = EXCLUDED.value",
    )
    .bind(ts)
    .bind(&ids)
    .bind(&vals)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}
