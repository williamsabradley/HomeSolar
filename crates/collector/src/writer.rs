use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// Keep one finite value per tag (the last one given), in first-seen order.
pub fn dedupe(values: &[(i32, f64)]) -> (Vec<i32>, Vec<f64>) {
    let mut pos: HashMap<i32, usize> = HashMap::new();
    let (mut ids, mut vals) = (Vec::new(), Vec::new());
    for &(id, v) in values.iter().filter(|(_, v)| v.is_finite()) {
        match pos.get(&id) {
            Some(&i) => vals[i] = v,
            None => {
                pos.insert(id, ids.len());
                ids.push(id);
                vals.push(v);
            }
        }
    }
    (ids, vals)
}

/// Insert one poll's values into `samples` and upsert `tag_latest`. Nothing is written for an
/// empty poll.
pub async fn write(pool: &PgPool, ts: DateTime<Utc>, values: &[(i32, f64)]) -> anyhow::Result<()> {
    let (ids, vals) = dedupe(values);
    if ids.is_empty() {
        return Ok(());
    }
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
         ON CONFLICT (tag_id) DO UPDATE SET ts = EXCLUDED.ts, value = EXCLUDED.value
         WHERE tag_latest.ts <= EXCLUDED.ts",
    )
    .bind(ts)
    .bind(&ids)
    .bind(&vals)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedupe_keeps_last_finite() {
        let (ids, vals) = dedupe(&[(1, 1.0), (2, 2.0), (1, 3.0), (3, f64::NAN)]);
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(vals, vec![3.0, 2.0]);
    }
}
