//! Unit 6 (dashboard builder): user-built dashboard pages.
//!
//! A dashboard is `{id, slug, title, position, widgets, options, created_at, updated_at}`. `widgets`
//! is a JSON array of WidgetDef (`{id, type, title, tags, x, y, w, h, options}`, react-grid-layout
//! units on a 12-column grid) and `options` holds dashboard settings such as the default time range
//! and auto-refresh interval. Slugs are generated from the title and are unique; they stay stable
//! when a dashboard is renamed (pass `slug` explicitly to change one). `position` orders the nav.
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Map, Value};
use sqlx::PgPool;

use crate::{AppError, AppResult, AppState};

#[derive(Serialize, sqlx::FromRow)]
pub struct Dashboard {
    pub id: i32,
    pub slug: String,
    pub title: String,
    pub position: i32,
    pub widgets: Value,
    pub options: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str = "id, slug, title, position, widgets, options, created_at, updated_at";

/// Slugs that collide with static routes under `/dashboards/`.
const RESERVED_SLUGS: [&str; 2] = ["order", "import"];
const MAX_TITLE: usize = 100;
const MAX_SLUG: usize = 64;
const MAX_WIDGETS: usize = 200;
/// Format marker of exported dashboard files.
const EXPORT_FORMAT: &str = "homesolar-dashboard";

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

/// Parse a request body as JSON, mapping any syntax error to a JSON 400 (axum's `Json` extractor
/// answers 415/422 with a plain-text body).
fn parse_json(body: &Bytes) -> AppResult<Value> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Err(bad("request body must be JSON"));
    }
    serde_json::from_slice(body).map_err(|e| bad(format!("invalid JSON: {e}")))
}

fn as_object(v: Value, what: &str) -> AppResult<Map<String, Value>> {
    match v {
        Value::Object(m) => Ok(m),
        _ => Err(bad(format!("{what} must be a JSON object"))),
    }
}

// ---------- validation ----------

fn validate_title(v: &Value) -> AppResult<String> {
    let s = v
        .as_str()
        .ok_or_else(|| bad("title must be a string"))?
        .trim();
    if s.is_empty() {
        return Err(bad("title must not be empty"));
    }
    if s.chars().count() > MAX_TITLE {
        return Err(bad(format!("title is longer than {MAX_TITLE} characters")));
    }
    Ok(s.to_string())
}

fn validate_slug(v: &Value) -> AppResult<String> {
    let s = v
        .as_str()
        .ok_or_else(|| bad("slug must be a string"))?
        .trim();
    let ok = !s.is_empty()
        && s.len() <= MAX_SLUG
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !s.starts_with('-')
        && !s.ends_with('-');
    if !ok {
        return Err(bad(format!(
            "slug must be 1-{MAX_SLUG} characters of [a-z0-9-] without leading or trailing '-'"
        )));
    }
    if RESERVED_SLUGS.contains(&s) {
        return Err(bad(format!("slug {s:?} is reserved")));
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        return Err(bad(
            "slug must not be all digits (it would shadow a dashboard id)",
        ));
    }
    Ok(s.to_string())
}

fn finite_number(w: &Map<String, Value>, k: &str, i: usize, min: f64) -> AppResult<f64> {
    let n = w
        .get(k)
        .and_then(Value::as_f64)
        .ok_or_else(|| bad(format!("widgets[{i}].{k} must be a number")))?;
    if !n.is_finite() || n < min || n > 10_000.0 {
        return Err(bad(format!("widgets[{i}].{k} is out of range")));
    }
    Ok(n)
}

/// Validate a `widgets` array and normalise each WidgetDef (missing `title`/`tags`/`options` are
/// filled in; unknown extra fields are kept so newer clients can store more).
pub fn validate_widgets(v: Value) -> AppResult<Value> {
    let Value::Array(items) = v else {
        return Err(bad("widgets must be an array"));
    };
    if items.len() > MAX_WIDGETS {
        return Err(bad(format!("at most {MAX_WIDGETS} widgets per dashboard")));
    }
    let mut ids = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.into_iter().enumerate() {
        let Value::Object(mut w) = item else {
            return Err(bad(format!("widgets[{i}] must be an object")));
        };
        let id = match w.get("id") {
            Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 100 => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => return Err(bad(format!("widgets[{i}].id must be a non-empty string"))),
        };
        if !ids.insert(id.clone()) {
            return Err(bad(format!("duplicate widget id {id:?}")));
        }
        w.insert("id".into(), Value::String(id));
        match w.get("type") {
            Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 50 => {}
            _ => return Err(bad(format!("widgets[{i}].type must be a non-empty string"))),
        }
        finite_number(&w, "x", i, 0.0)?;
        finite_number(&w, "y", i, 0.0)?;
        if finite_number(&w, "w", i, 0.0)? <= 0.0 {
            return Err(bad(format!("widgets[{i}].w must be positive")));
        }
        if finite_number(&w, "h", i, 0.0)? <= 0.0 {
            return Err(bad(format!("widgets[{i}].h must be positive")));
        }
        match w.get("title") {
            None | Some(Value::Null) => {
                w.insert("title".into(), Value::String(String::new()));
            }
            Some(Value::String(_)) => {}
            Some(_) => return Err(bad(format!("widgets[{i}].title must be a string"))),
        }
        match w.get("tags") {
            None | Some(Value::Null) => {
                w.insert("tags".into(), json!([]));
            }
            Some(Value::Array(a)) if a.iter().all(Value::is_string) => {}
            Some(_) => {
                return Err(bad(format!(
                    "widgets[{i}].tags must be an array of tag keys"
                )))
            }
        }
        match w.get("options") {
            None | Some(Value::Null) => {
                w.insert("options".into(), json!({}));
            }
            Some(Value::Object(_)) => {}
            Some(_) => return Err(bad(format!("widgets[{i}].options must be an object"))),
        }
        out.push(Value::Object(w));
    }
    Ok(Value::Array(out))
}

/// Validate dashboard `options` (an object; `range` a string or `{from,to}`, `refresh_s` ≥ 0).
pub fn validate_options(v: Value) -> AppResult<Value> {
    let o = as_object(v, "options")?;
    match o.get("range") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(Value::Object(r))
            if r.get("from").is_some_and(valid_endpoint)
                && r.get("to").is_none_or(|t| t.is_null() || valid_endpoint(t)) => {}
        Some(_) => return Err(bad("options.range must be a string or {from,to}")),
    }
    match o.get("refresh_s") {
        None | Some(Value::Null) => {}
        Some(n) if n.as_f64().is_some_and(|f| (0.0..=86_400.0).contains(&f)) => {}
        Some(_) => {
            return Err(bad(
                "options.refresh_s must be a number of seconds (0-86400)",
            ))
        }
    }
    Ok(Value::Object(o))
}

/// A range endpoint: a number (epoch ms) or a non-empty string ('now-6h', RFC3339, ...).
fn valid_endpoint(v: &Value) -> bool {
    match v {
        Value::Number(_) => true,
        Value::String(s) => !s.trim().is_empty(),
        _ => false,
    }
}

// ---------- slugs ----------

/// Turn a title into a slug base: lowercase ASCII letters/digits, other runs become '-'.
pub fn slugify(title: &str) -> String {
    let mut s = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let mut s: String = s.trim_end_matches('-').chars().take(48).collect();
    while s.ends_with('-') {
        s.pop();
    }
    // Never all digits: GET /dashboards/:slug falls back to ids.
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
        s = format!("d-{s}");
    }
    if s.is_empty() || RESERVED_SLUGS.contains(&s.as_str()) {
        s = if s.is_empty() {
            "dashboard".into()
        } else {
            format!("{s}-page")
        };
    }
    s
}

/// First free slug among `base`, `base-2`, `base-3`, … (ignoring dashboard `except`).
async fn unique_slug(pool: &PgPool, base: &str, except: Option<i32>) -> AppResult<String> {
    let taken: Vec<String> = sqlx::query_scalar(
        "SELECT slug FROM dashboards WHERE (slug = $1 OR slug LIKE $1 || '-%') AND id IS DISTINCT FROM $2",
    )
    .bind(base)
    .bind(except)
    .fetch_all(pool)
    .await?;
    if !taken.iter().any(|t| t == base) {
        return Ok(base.to_string());
    }
    let n = (2..)
        .find(|n| !taken.contains(&format!("{base}-{n}")))
        .expect("unbounded range");
    Ok(format!("{base}-{n}"))
}

fn is_unique_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("23505"))
}

/// Insert a dashboard at the end of the order with a unique slug derived from `slug_base`.
async fn insert(
    pool: &PgPool,
    slug_base: &str,
    title: &str,
    widgets: &Value,
    options: &Value,
) -> AppResult<Dashboard> {
    // Retry on a concurrent insert that grabbed the same slug.
    for _ in 0..5 {
        let slug = unique_slug(pool, slug_base, None).await?;
        let res = sqlx::query_as(&format!(
            "INSERT INTO dashboards (slug, title, position, widgets, options)
             VALUES ($1, $2, (SELECT COALESCE(MAX(position) + 1, 0) FROM dashboards), $3, $4)
             RETURNING {COLUMNS}"
        ))
        .bind(&slug)
        .bind(title)
        .bind(widgets)
        .bind(options)
        .fetch_one(pool)
        .await;
        match res {
            Ok(d) => return Ok(d),
            Err(e) if is_unique_violation(&e) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err(AppError::Other(anyhow::anyhow!(
        "could not allocate a unique slug for {slug_base:?}"
    )))
}

fn parse_id(id: &str) -> AppResult<i32> {
    id.parse().map_err(|_| AppError::NotFound)
}

async fn fetch_by_id(pool: &PgPool, id: i32) -> AppResult<Dashboard> {
    Ok(
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM dashboards WHERE id = $1"))
            .bind(id)
            .fetch_one(pool)
            .await?,
    )
}

// ---------- handlers ----------

async fn list(State(st): State<AppState>) -> AppResult<Json<Vec<Dashboard>>> {
    let rows = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM dashboards ORDER BY position, id"
    ))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(rows))
}

/// `GET /dashboards/:slug`: by slug, falling back to a numeric id.
async fn get_one(
    State(st): State<AppState>,
    Path(slug): Path<String>,
) -> AppResult<Json<Dashboard>> {
    let row: Option<Dashboard> =
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM dashboards WHERE slug = $1"))
            .bind(&slug)
            .fetch_optional(&st.pool)
            .await?;
    match row {
        Some(d) => Ok(Json(d)),
        None => Ok(Json(fetch_by_id(&st.pool, parse_id(&slug)?).await?)),
    }
}

async fn create(State(st): State<AppState>, body: Bytes) -> AppResult<Json<Dashboard>> {
    let b = as_object(parse_json(&body)?, "body")?;
    let title = validate_title(b.get("title").unwrap_or(&Value::Null))?;
    let widgets = validate_widgets(b.get("widgets").cloned().unwrap_or_else(|| json!([])))?;
    let options = validate_options(b.get("options").cloned().unwrap_or_else(|| json!({})))?;
    let base = match b.get("slug") {
        None | Some(Value::Null) => slugify(&title),
        Some(v) => validate_slug(v)?,
    };
    Ok(Json(
        insert(&st.pool, &base, &title, &widgets, &options).await?,
    ))
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> AppResult<Json<Dashboard>> {
    let id = parse_id(&id)?;
    let b = as_object(parse_json(&body)?, "body")?;
    let cur = fetch_by_id(&st.pool, id).await?;
    let title = match b.get("title") {
        None => cur.title,
        Some(v) => validate_title(v)?,
    };
    let widgets = match b.get("widgets") {
        None => cur.widgets,
        Some(v) => validate_widgets(v.clone())?,
    };
    let options = match b.get("options") {
        None => cur.options,
        Some(v) => validate_options(v.clone())?,
    };
    let slug = match b.get("slug") {
        None => cur.slug,
        Some(v) => {
            let s = validate_slug(v)?;
            if s != cur.slug && unique_slug(&st.pool, &s, Some(id)).await? != s {
                return Err(bad(format!("slug {s:?} is already used")));
            }
            s
        }
    };
    let res = sqlx::query_as(&format!(
        "UPDATE dashboards SET title = $2, widgets = $3, options = $4, slug = $5, updated_at = now()
         WHERE id = $1 RETURNING {COLUMNS}"
    ))
    .bind(id)
    .bind(&title)
    .bind(&widgets)
    .bind(&options)
    .bind(&slug)
    .fetch_one(&st.pool)
    .await;
    match res {
        Ok(d) => Ok(Json(d)),
        Err(e) if is_unique_violation(&e) => Err(bad(format!("slug {slug:?} is already used"))),
        Err(e) => Err(e.into()),
    }
}

async fn remove(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Json<Value>> {
    let id = parse_id(&id)?;
    let slug: Option<String> =
        sqlx::query_scalar("DELETE FROM dashboards WHERE id = $1 RETURNING slug")
            .bind(id)
            .fetch_optional(&st.pool)
            .await?;
    let slug = slug.ok_or(AppError::NotFound)?;
    Ok(Json(json!({ "ok": true, "id": id, "slug": slug })))
}

/// `PUT /dashboards/order [id, …]`: listed dashboards get positions 0..n in that order; any not
/// listed keep their relative order after them. Returns the reordered list.
async fn reorder(State(st): State<AppState>, body: Bytes) -> AppResult<Json<Vec<Dashboard>>> {
    let Value::Array(items) = parse_json(&body)? else {
        return Err(bad("body must be an array of dashboard ids"));
    };
    let mut ids: Vec<i32> = Vec::with_capacity(items.len());
    for v in &items {
        let id = v
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| bad("body must be an array of dashboard ids"))?;
        if ids.contains(&id) {
            return Err(bad(format!("dashboard {id} is listed twice")));
        }
        ids.push(id);
    }
    let mut tx = st.pool.begin().await?;
    // Serialise concurrent reorders.
    sqlx::query("LOCK TABLE dashboards IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let existing: Vec<i32> = sqlx::query_scalar("SELECT id FROM dashboards ORDER BY position, id")
        .fetch_all(&mut *tx)
        .await?;
    if let Some(unknown) = ids.iter().find(|id| !existing.contains(id)) {
        return Err(bad(format!("unknown dashboard id {unknown}")));
    }
    let rest = existing.iter().filter(|id| !ids.contains(id)).copied();
    let all: Vec<i32> = ids.iter().copied().chain(rest).collect();
    let positions: Vec<i32> = (0..all.len() as i32).collect();
    sqlx::query(
        "UPDATE dashboards d SET position = x.pos
         FROM UNNEST($1::int[], $2::int[]) AS x(id, pos) WHERE d.id = x.id",
    )
    .bind(&all)
    .bind(&positions)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    list(State(st)).await
}

async fn duplicate(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> AppResult<Json<Dashboard>> {
    let cur = fetch_by_id(&st.pool, parse_id(&id)?).await?;
    const SUFFIX: &str = " (copy)";
    let base: String = cur.title.chars().take(MAX_TITLE - SUFFIX.len()).collect();
    let title = format!("{}{SUFFIX}", base.trim_end());
    Ok(Json(
        insert(
            &st.pool,
            &slugify(&title),
            &title,
            &cur.widgets,
            &cur.options,
        )
        .await?,
    ))
}

/// `GET /dashboards/:id/export`: a self-contained JSON file for backup or sharing between installs.
async fn export(State(st): State<AppState>, Path(id): Path<String>) -> AppResult<Response> {
    let d = fetch_by_id(&st.pool, parse_id(&id)?).await?;
    let body = json!({
        "format": EXPORT_FORMAT,
        "version": 1,
        "exported_at": Utc::now(),
        "slug": d.slug,
        "title": d.title,
        "widgets": d.widgets,
        "options": d.options,
    });
    Ok((
        [(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"dashboard-{}.json\"", d.slug),
        )],
        Json(body),
    )
        .into_response())
}

/// `POST /dashboards/import`: create a dashboard from an export (or any `{title, widgets?, options?}`).
/// The exported slug is reused when free, otherwise a unique one is derived. Always appended last.
async fn import(State(st): State<AppState>, body: Bytes) -> AppResult<Json<Dashboard>> {
    let b = as_object(parse_json(&body)?, "body")?;
    if let Some(f) = b.get("format") {
        if f.as_str() != Some(EXPORT_FORMAT) {
            return Err(bad("not a HomeSolar dashboard export"));
        }
    }
    if let Some(v) = b.get("version") {
        if v.as_i64().is_none_or(|n| n > 1) {
            return Err(bad("unsupported dashboard export version"));
        }
    }
    let title = validate_title(b.get("title").unwrap_or(&Value::Null))?;
    let widgets = validate_widgets(b.get("widgets").cloned().unwrap_or_else(|| json!([])))?;
    let options = validate_options(b.get("options").cloned().unwrap_or_else(|| json!({})))?;
    // Keep the exported slug when it is free here; otherwise derive one from the title.
    let base = match b.get("slug").map(validate_slug) {
        Some(Ok(s)) if unique_slug(&st.pool, &s, None).await? == s => s,
        _ => slugify(&title),
    };
    Ok(Json(
        insert(&st.pool, &base, &title, &widgets, &options).await?,
    ))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/dashboards", get(list).post(create))
        .route("/dashboards/order", put(reorder))
        .route("/dashboards/import", post(import))
        .route("/dashboards/{id}", get(get_one).put(update).delete(remove))
        .route("/dashboards/{id}/duplicate", post(duplicate))
        .route("/dashboards/{id}/export", get(export))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slugify("Overview"), "overview");
        assert_eq!(slugify("  Solar & Grid — Today!  "), "solar-grid-today");
        assert_eq!(slugify("Énergie été"), "energie-ete");
        assert_eq!(slugify("!!!"), "dashboard");
        assert_eq!(slugify("Order"), "order-page");
        assert_eq!(slugify("2025"), "d-2025");
        assert!(validate_slug(&json!("2025")).is_err());
        assert!(validate_options(json!({"range": {"from": null}})).is_err());
        assert!(validate_options(json!({"range": {"from": "now-1d", "to": true}})).is_err());
        assert!(validate_options(json!({"range": {"from": 1, "to": 2}})).is_ok());
        assert_eq!(slugify(&"x".repeat(80)).len(), 48);
        assert!(validate_slug(&json!("ok-slug-2")).is_ok());
        for bad in ["", "-a", "a-", "A", "a b", "order", "import"] {
            assert!(validate_slug(&json!(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn widgets() {
        let ok =
            validate_widgets(json!([{"id": "a", "type": "line", "x": 0, "y": 0, "w": 6, "h": 4}]))
                .unwrap();
        assert_eq!(ok[0]["tags"], json!([]));
        assert_eq!(ok[0]["options"], json!({}));
        assert_eq!(ok[0]["title"], "");
        for bad in [
            json!({}),
            json!([1]),
            json!([{"type": "line", "x": 0, "y": 0, "w": 1, "h": 1}]),
            json!([{"id": "a", "x": 0, "y": 0, "w": 1, "h": 1}]),
            json!([{"id": "a", "type": "line", "x": "0", "y": 0, "w": 1, "h": 1}]),
            json!([{"id": "a", "type": "line", "x": 0, "y": 0, "w": 0, "h": 1}]),
            json!([{"id": "a", "type": "line", "x": -1, "y": 0, "w": 1, "h": 1}]),
            json!([{"id": "a", "type": "line", "x": 0, "y": 0, "w": 1, "h": 1, "tags": "pv"}]),
            json!([{"id": "a", "type": "line", "x": 0, "y": 0, "w": 1, "h": 1, "options": []}]),
            json!([
                {"id": "a", "type": "line", "x": 0, "y": 0, "w": 1, "h": 1},
                {"id": "a", "type": "gauge", "x": 1, "y": 0, "w": 1, "h": 1}
            ]),
        ] {
            assert!(validate_widgets(bad.clone()).is_err(), "{bad}");
        }
    }
}
