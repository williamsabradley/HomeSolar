//! Unit 2 (register catalog): list, get, create, update and delete tags.
//!
//! Tags seeded from registers.yaml are re-upserted by key on every server start. Editing any
//! yaml-managed field here sets `user_modified`, which makes seeding skip the row (migration 0102).
//! `enabled` is never touched by seeding, so toggling it alone does not set the flag.
use axum::{
    extract::{Path, Query, State},
    routing::get,
    Json, Router,
};
use common::registers::{DType, RegisterFile, Tag, TAG_COLUMNS};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{AppError, AppResult, AppState};

/// A tag row plus the unit-2 `user_modified` flag.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TagOut {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub tag: Tag,
    pub user_modified: bool,
}

pub const KINDS: [&str; 4] = ["gauge", "counter", "daily", "state"];

/// Deserialize a JSON body, mapping shape errors to 400 (axum's `Json` would give 422).
pub fn parse_body<T: serde::de::DeserializeOwned>(v: Value) -> AppResult<T> {
    serde_json::from_value(v).map_err(|e| AppError::BadRequest(format!("invalid body: {e}")))
}

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

/// Keys: 1..=64 chars of `[a-z0-9_]`, starting with a letter or `_` so they never look like an
/// id (tags are addressable by id or key) and can be referenced from virtual-tag expressions.
pub fn validate_key(key: &str) -> AppResult<()> {
    let ok = !key.is_empty()
        && key.len() <= 64
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !key.starts_with(|c: char| c.is_ascii_digit())
        // Reserved: virtual-tag expressions read these as constants.
        && !matches!(key, "e" | "pi");
    if ok {
        Ok(())
    } else {
        Err(bad(
            "key must be 1-64 characters of [a-z0-9_], must not start with a digit, and must not be `e` or `pi` (reserved function or constant names)",
        ))
    }
}

fn validate_kind(kind: &str) -> AppResult<()> {
    if KINDS.contains(&kind) {
        Ok(())
    } else {
        Err(bad(format!("kind must be one of {}", KINDS.join(", "))))
    }
}

fn validate_dtype(dtype: &str) -> AppResult<DType> {
    DType::parse(dtype).ok_or_else(|| bad("dtype must be one of u16, i16, u32, i32"))
}

fn validate_fc(fc: i64) -> AppResult<i16> {
    match fc {
        3 | 4 => Ok(fc as i16),
        _ => Err(bad("fc must be 3 (holding) or 4 (input)")),
    }
}

/// Highest register (exclusive end) a tag may reach. Leaves headroom below 65535 so the collector's
/// u16 block-planning arithmetic (start + count + gap) cannot overflow.
pub const MAX_REGISTER_END: i64 = 65_500;

fn validate_address(address: i64, dtype: DType) -> AppResult<i32> {
    if address < 0 || address + dtype.words() as i64 > MAX_REGISTER_END {
        return Err(bad(format!(
            "address must be 0..{} for this dtype",
            MAX_REGISTER_END - dtype.words() as i64
        )));
    }
    Ok(address as i32)
}

fn validate_scale(scale: f64) -> AppResult<()> {
    if scale.is_finite() && scale != 0.0 {
        Ok(())
    } else {
        Err(bad("scale must be a finite, non-zero number"))
    }
}

fn validate_text(field: &str, v: &str, required: bool, max: usize) -> AppResult<()> {
    if required && v.trim().is_empty() {
        return Err(bad(format!("{field} must not be empty")));
    }
    if v.chars().count() > max {
        return Err(bad(format!("{field} must be at most {max} characters")));
    }
    Ok(())
}

/// Look a tag up by id or key (404 if missing).
pub async fn fetch<'e, E: sqlx::PgExecutor<'e>>(ex: E, id: &str) -> AppResult<TagOut> {
    fetch_sql(ex, id, "").await
}

async fn fetch_sql<'e, E: sqlx::PgExecutor<'e>>(
    ex: E,
    id: &str,
    suffix: &str,
) -> AppResult<TagOut> {
    let sql =
        format!("SELECT {TAG_COLUMNS}, user_modified FROM tags WHERE id = $1 OR key = $2 {suffix}");
    sqlx::query_as(&sql)
        .bind(id.parse::<i32>().ok())
        .bind(id)
        .fetch_optional(ex)
        .await?
        .ok_or(AppError::NotFound)
}

async fn list(State(st): State<AppState>) -> AppResult<Json<Vec<TagOut>>> {
    let tags = sqlx::query_as(&format!(
        "SELECT {TAG_COLUMNS}, user_modified FROM tags ORDER BY grp, address"
    ))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(tags))
}

async fn get_one(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Json<TagOut>> {
    Ok(Json(fetch(&st.pool, &id).await?))
}

/// Partial update. `user_modified: false` hands the row back to registers.yaml on next start.
#[derive(Debug, Default, Deserialize)]
pub struct TagPatch {
    pub name: Option<String>,
    pub grp: Option<String>,
    pub unit: Option<String>,
    pub scale: Option<f64>,
    pub enabled: Option<bool>,
    pub kind: Option<String>,
    pub description: Option<String>,
    pub address: Option<i64>,
    pub fc: Option<i64>,
    pub dtype: Option<String>,
    pub user_modified: Option<bool>,
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> AppResult<Json<TagOut>> {
    let p: TagPatch = parse_body(body)?;
    // Lock the row so concurrent patches don't overwrite each other with stale fields.
    let mut tx = st.pool.begin().await?;
    let cur = fetch_sql(&mut *tx, &id, "FOR UPDATE").await?;
    let mut t = cur.tag.clone();
    if t.is_virtual() && (p.address.is_some() || p.fc.is_some() || p.dtype.is_some()) {
        return Err(bad(
            "address/fc/dtype do not apply to virtual tags (edit them under /api/virtuals)",
        ));
    }
    let mut changed = false;
    let mut set_str = |dst: &mut String, v: Option<String>| {
        if let Some(v) = v {
            let v = v.trim().to_string();
            if *dst != v {
                *dst = v;
                changed = true;
            }
        }
    };
    set_str(&mut t.name, p.name);
    set_str(&mut t.grp, p.grp);
    set_str(&mut t.unit, p.unit);
    set_str(&mut t.kind, p.kind);
    set_str(&mut t.description, p.description);
    set_str(&mut t.dtype, p.dtype);
    if let Some(s) = p.scale {
        validate_scale(s)?;
        if s != t.scale {
            t.scale = s;
            changed = true;
        }
    }
    // Modbus-only fields (rejected above for virtual tags).
    if !t.is_virtual() {
        let dtype = validate_dtype(&t.dtype)?;
        if let Some(fc) = p.fc {
            let fc = validate_fc(fc)?;
            if fc != t.fc {
                t.fc = fc;
                changed = true;
            }
        }
        let a = validate_address(p.address.unwrap_or(t.address as i64), dtype)?;
        if a != t.address {
            t.address = a;
            changed = true;
        }
    }
    validate_text("name", &t.name, true, 100)?;
    validate_text("grp", &t.grp, true, 40)?;
    validate_text("unit", &t.unit, false, 20)?;
    validate_text("description", &t.description, false, 1000)?;
    validate_kind(&t.kind)?;
    if let Some(e) = p.enabled {
        t.enabled = e;
    }
    let user_modified = p.user_modified.unwrap_or(cur.user_modified || changed);

    let out: TagOut = sqlx::query_as(&format!(
        "UPDATE tags SET name=$2, grp=$3, unit=$4, scale=$5, enabled=$6, kind=$7, description=$8,
           address=$9, fc=$10, dtype=$11, user_modified=$12
         WHERE id=$1 RETURNING {TAG_COLUMNS}, user_modified"
    ))
    .bind(t.id)
    .bind(&t.name)
    .bind(&t.grp)
    .bind(&t.unit)
    .bind(t.scale)
    .bind(t.enabled)
    .bind(&t.kind)
    .bind(&t.description)
    .bind(t.address)
    .bind(t.fc)
    .bind(&t.dtype)
    .bind(user_modified)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct NewTag {
    pub key: String,
    pub name: String,
    #[serde(default = "default_grp")]
    pub grp: String,
    pub address: i64,
    #[serde(default = "default_fc")]
    pub fc: i64,
    pub dtype: String,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub unit: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub description: String,
}
fn default_grp() -> String {
    "custom".into()
}
fn default_fc() -> i64 {
    4
}
fn default_scale() -> f64 {
    1.0
}
fn default_kind() -> String {
    "gauge".into()
}
fn default_true() -> bool {
    true
}

async fn create(State(st): State<AppState>, Json(body): Json<Value>) -> AppResult<Json<TagOut>> {
    let n: NewTag = parse_body(body)?;
    let key = n.key.trim();
    validate_key(key)?;
    let name = n.name.trim();
    let grp = n.grp.trim();
    let unit = n.unit.trim();
    let description = n.description.trim();
    validate_text("name", name, true, 100)?;
    validate_text("grp", grp, true, 40)?;
    validate_text("unit", unit, false, 20)?;
    validate_text("description", description, false, 1000)?;
    let dtype = validate_dtype(&n.dtype)?;
    let fc = validate_fc(n.fc)?;
    let address = validate_address(n.address, dtype)?;
    validate_scale(n.scale)?;
    validate_kind(&n.kind)?;

    // user_modified = true: a later registers.yaml entry with the same key must not clobber it.
    let res: Option<TagOut> = sqlx::query_as(&format!(
        "INSERT INTO tags (key, name, grp, address, fc, dtype, scale, unit, kind, enabled, verified,
            description, source, user_modified)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,false,$11,'modbus',true)
         ON CONFLICT (key) DO NOTHING
         RETURNING {TAG_COLUMNS}, user_modified"
    ))
    .bind(key)
    .bind(name)
    .bind(grp)
    .bind(address)
    .bind(fc)
    .bind(dtype.as_str())
    .bind(n.scale)
    .bind(unit)
    .bind(&n.kind)
    .bind(n.enabled)
    .bind(description)
    .fetch_optional(&st.pool)
    .await?;
    res.map(Json)
        .ok_or_else(|| bad(format!("a tag with key {key:?} already exists")))
}

#[derive(Debug, Deserialize)]
struct DeleteQuery {
    #[serde(default)]
    force: bool,
}

/// Keys defined in registers.yaml (they are re-created on the next server start if deleted).
fn seeded_keys(st: &AppState) -> AppResult<Vec<String>> {
    let f = RegisterFile::load(&st.cfg.registers_file)?;
    Ok(f.registers.into_iter().map(|r| r.key).collect())
}

async fn remove(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(q): Query<DeleteQuery>,
) -> AppResult<Json<Value>> {
    let cur = fetch(&st.pool, &id).await?;
    if cur.tag.is_virtual() {
        return Err(bad("virtual tags are deleted via /api/virtuals"));
    }
    if !q.force && seeded_keys(&st)?.contains(&cur.tag.key) {
        return Err(bad(format!(
            "{} is defined in registers.yaml and will be re-created on the next restart; \
             disable it instead, or pass ?force=true to delete anyway",
            cur.tag.key
        )));
    }
    // Refuse while a virtual tag's expression references this key (it would silently stop).
    let exprs: Vec<(String, String)> = sqlx::query_as(
        "SELECT key, expression FROM tags WHERE source = 'virtual' AND expression IS NOT NULL",
    )
    .fetch_all(&st.pool)
    .await?;
    let users: Vec<String> = exprs
        .into_iter()
        .filter(|(_, e)| {
            common::expr::Expr::parse(e)
                .map(|x| x.refs().iter().any(|r| r == &cur.tag.key))
                .unwrap_or(false)
        })
        .map(|(k, _)| k)
        .collect();
    if !users.is_empty() {
        return Err(bad(format!(
            "{} is used by virtual tag(s) {}; change or delete those first",
            cur.tag.key,
            users.join(", ")
        )));
    }
    // Samples have no FK and are kept until rollover; tag_latest cascades.
    sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(cur.tag.id)
        .execute(&st.pool)
        .await?;
    Ok(Json(
        serde_json::json!({ "ok": true, "id": cur.tag.id, "key": cur.tag.key }),
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/tags", get(list).post(create))
        .route("/tags/{id}", get(get_one).put(update).delete(remove))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert!(validate_key("pv_power").is_ok());
        assert!(validate_key("_x1").is_ok());
        assert!(validate_key("1abc").is_err());
        assert!(validate_key("").is_err());
        assert!(validate_key("Bad").is_err());
        assert!(validate_key("a-b").is_err());
        assert!(validate_key(&"a".repeat(65)).is_err());
    }

    #[test]
    fn address_bounds() {
        assert!(validate_address(65498, DType::U32).is_ok());
        assert!(validate_address(65499, DType::U32).is_err());
        assert!(validate_address(65535, DType::U16).is_err());
        assert!(validate_address(-1, DType::U16).is_err());
    }
}
