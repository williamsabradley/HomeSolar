//! Unit 10: events API (history, active alerts, acknowledge, rules, thresholds, summary).
//! The detector itself lives in `crate::events`.
use std::collections::{BTreeMap, HashSet};

use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::cookie::SignedCookieJar;
use chrono::{Duration, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::util::parse_time;
use crate::events::{
    validate_rules, Event, EventConfig, Rule, Severity, CONFIG_KEY, EVENT_COLS, RULES_KEY,
};
use crate::{AppError, AppResult, AppState};

/// Background job: the event detector (started from `jobs.rs`).
pub fn spawn_monitor(state: AppState) {
    crate::events::spawn(state);
}

#[derive(Debug, Deserialize, Default)]
pub struct ListQuery {
    from: Option<String>,
    to: Option<String>,
    /// Comma-separated severities.
    severity: Option<String>,
    /// Comma-separated kinds.
    kind: Option<String>,
    active: Option<bool>,
    acknowledged: Option<bool>,
    /// Case-insensitive search in message, kind and tag.
    q: Option<String>,
    limit: Option<i64>,
    offset: Option<i64>,
}

fn list_param(s: &Option<String>) -> Option<Vec<String>> {
    let v: Vec<String> = s
        .as_deref()?
        .split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
    (!v.is_empty()).then_some(v)
}

/// Escape `%`, `_` and `\` for a LIKE pattern.
fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

const FILTER: &str = "($1::timestamptz IS NULL OR ts >= $1)
    AND ($2::timestamptz IS NULL OR ts < $2)
    AND ($3::text[] IS NULL OR severity = ANY($3))
    AND ($4::text[] IS NULL OR kind = ANY($4))
    AND ($5::bool IS NULL OR (cleared_at IS NULL) = $5)
    AND ($6::bool IS NULL OR (acknowledged_at IS NOT NULL) = $6)
    AND ($7::text IS NULL OR message ILIKE $7 OR kind ILIKE $7 OR coalesce(tag, '') ILIKE $7)";

async fn list(State(st): State<AppState>, Query(q): Query<ListQuery>) -> AppResult<Json<Value>> {
    let now = Utc::now();
    let from = q.from.as_deref().map(|s| parse_time(s, now)).transpose()?;
    let to = q.to.as_deref().map(|s| parse_time(s, now)).transpose()?;
    let severity = list_param(&q.severity);
    if let Some(bad) = severity
        .iter()
        .flatten()
        .find(|s| Severity::parse(s).is_none())
    {
        return Err(AppError::BadRequest(format!(
            "bad severity {bad:?} (info, warning or fault)"
        )));
    }
    let kind = list_param(&q.kind);
    let search =
        q.q.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", like_escape(s)));
    let limit = q.limit.unwrap_or(100);
    if !(1..=1000).contains(&limit) {
        return Err(AppError::BadRequest("limit must be 1..1000".into()));
    }
    let offset = q.offset.unwrap_or(0);
    if offset < 0 {
        return Err(AppError::BadRequest("offset must be ≥ 0".into()));
    }
    let total: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM events WHERE {FILTER}"))
        .bind(from)
        .bind(to)
        .bind(&severity)
        .bind(&kind)
        .bind(q.active)
        .bind(q.acknowledged)
        .bind(&search)
        .fetch_one(&st.pool)
        .await?;
    let events: Vec<Event> = sqlx::query_as(&format!(
        "SELECT {EVENT_COLS} FROM events WHERE {FILTER} ORDER BY ts DESC, id DESC LIMIT $8 OFFSET $9"
    ))
    .bind(from)
    .bind(to)
    .bind(&severity)
    .bind(&kind)
    .bind(q.active)
    .bind(q.acknowledged)
    .bind(&search)
    .bind(limit)
    .bind(offset)
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(json!({
        "total": total,
        "limit": limit,
        "offset": offset,
        "events": events,
    })))
}

async fn active(State(st): State<AppState>) -> AppResult<Json<Vec<Event>>> {
    let events: Vec<Event> = sqlx::query_as(&format!(
        "SELECT {EVENT_COLS} FROM events WHERE cleared_at IS NULL ORDER BY ts DESC, id DESC LIMIT 500"
    ))
    .fetch_all(&st.pool)
    .await?;
    Ok(Json(events))
}

async fn ack(
    State(st): State<AppState>,
    jar: SignedCookieJar,
    Path(id): Path<i64>,
) -> AppResult<Json<Event>> {
    let user = crate::auth::session_user(&jar);
    let ev: Option<Event> = sqlx::query_as(&format!(
        "UPDATE events SET acknowledged_at = coalesce(acknowledged_at, now()),
                acknowledged_by = CASE WHEN acknowledged_at IS NULL THEN $2 ELSE acknowledged_by END
         WHERE id = $1 RETURNING {EVENT_COLS}"
    ))
    .bind(id)
    .bind(user)
    .fetch_optional(&st.pool)
    .await?;
    let ev = ev.ok_or(AppError::NotFound)?;
    st.live.publish(crate::events::ws_message(&ev));
    Ok(Json(ev))
}

async fn ack_all(State(st): State<AppState>, jar: SignedCookieJar) -> AppResult<Json<Value>> {
    let user = crate::auth::session_user(&jar);
    let n = sqlx::query(
        "UPDATE events SET acknowledged_at = now(), acknowledged_by = $1 WHERE acknowledged_at IS NULL",
    )
    .bind(user)
    .execute(&st.pool)
    .await?
    .rows_affected();
    // Push the (now acknowledged) active events so other clients update at once.
    if n > 0 {
        let active: Vec<Event> = sqlx::query_as(&format!(
            "SELECT {EVENT_COLS} FROM events WHERE cleared_at IS NULL ORDER BY ts DESC LIMIT 500"
        ))
        .fetch_all(&st.pool)
        .await?;
        for ev in &active {
            st.live.publish(crate::events::ws_message(ev));
        }
    }
    Ok(Json(json!({ "acknowledged": n })))
}

/// Parse a JSON body ourselves so shape errors are 400 (axum's `Json` rejects with 422).
fn parse_body<T: serde::de::DeserializeOwned>(body: Value) -> AppResult<T> {
    serde_json::from_value(body).map_err(|e| AppError::BadRequest(e.to_string()))
}

async fn get_rules(State(st): State<AppState>) -> AppResult<Json<Vec<Rule>>> {
    let rules: Vec<Rule> = common::settings::get(&st.pool, RULES_KEY)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("events: malformed {RULES_KEY}: {e:#}");
            None
        })
        .unwrap_or_default();
    Ok(Json(rules))
}

async fn put_rules(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<Vec<Rule>>> {
    let rules: Vec<Rule> = parse_body(body)?;
    let tags: HashSet<String> = sqlx::query_scalar("SELECT key FROM tags")
        .fetch_all(&st.pool)
        .await?
        .into_iter()
        .collect();
    let rules = validate_rules(rules, &tags).map_err(AppError::BadRequest)?;
    common::settings::set(&st.pool, RULES_KEY, &rules).await?;
    Ok(Json(rules))
}

async fn get_config(State(st): State<AppState>) -> AppResult<Json<EventConfig>> {
    let cfg: EventConfig = common::settings::get(&st.pool, CONFIG_KEY)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("events: malformed {CONFIG_KEY}: {e:#}");
            None
        })
        .unwrap_or_default();
    Ok(Json(cfg))
}

async fn put_config(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<EventConfig>> {
    let cfg: EventConfig = parse_body(body)?;
    cfg.validate().map_err(AppError::BadRequest)?;
    common::settings::set(&st.pool, CONFIG_KEY, &cfg).await?;
    Ok(Json(cfg))
}

#[derive(Debug, Default, Serialize, Clone, Copy)]
struct Counts {
    info: i64,
    warning: i64,
    fault: i64,
    total: i64,
}

impl Counts {
    fn add(&mut self, severity: &str, n: i64) {
        match severity {
            "info" => self.info += n,
            "warning" => self.warning += n,
            "fault" => self.fault += n,
            _ => {}
        }
        self.total += n;
    }
}

async fn summary(State(st): State<AppState>) -> AppResult<Json<Value>> {
    let rows: Vec<(String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT severity,
                count(*) FILTER (WHERE ts >= now() - interval '24 hours'),
                count(*) FILTER (WHERE ts >= now() - interval '7 days'),
                count(*) FILTER (WHERE cleared_at IS NULL),
                count(*) FILTER (WHERE cleared_at IS NULL AND acknowledged_at IS NULL)
         FROM events WHERE ts >= now() - interval '7 days' OR cleared_at IS NULL
         GROUP BY severity",
    )
    .fetch_all(&st.pool)
    .await?;
    // last 24 h, last 7 d, active, active and unacknowledged
    let mut c = [Counts::default(); 4];
    for (sev, a, b, act, unack) in rows {
        for (i, n) in [a, b, act, unack].into_iter().enumerate() {
            c[i].add(&sev, n);
        }
    }
    let [d1, d7, act, unack] = c;
    Ok(Json(json!({
        "last_24h": d1,
        "last_7d": d7,
        "active": act,
        "active_unacknowledged": unack,
        "active_count": act.total,
    })))
}

#[derive(Debug, Deserialize)]
struct DailyQuery {
    days: Option<i64>,
}

#[derive(Debug, Default, Serialize)]
struct DayCounts {
    date: NaiveDate,
    info: i64,
    warning: i64,
    fault: i64,
}

/// Events per local day and severity for the last `days` days (today included).
async fn daily(
    State(st): State<AppState>,
    Query(q): Query<DailyQuery>,
) -> AppResult<Json<Vec<DayCounts>>> {
    let days = q.days.unwrap_or(30);
    if !(1..=366).contains(&days) {
        return Err(AppError::BadRequest("days must be 1..366".into()));
    }
    let tz = st.cfg.timezone;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let first = today - Duration::days(days - 1);
    let from = crate::energy::local_midnight(tz, first).with_timezone(&Utc);
    let rows: Vec<(NaiveDate, String, i64)> = sqlx::query_as(
        "SELECT (ts AT TIME ZONE $2)::date AS d, severity, count(*)
         FROM events WHERE ts >= $1 GROUP BY 1, 2",
    )
    .bind(from)
    .bind(tz.name())
    .fetch_all(&st.pool)
    .await?;
    let mut map: BTreeMap<NaiveDate, DayCounts> = first
        .iter_days()
        .take_while(|d| *d <= today)
        .map(|date| {
            (
                date,
                DayCounts {
                    date,
                    ..Default::default()
                },
            )
        })
        .collect();
    for (d, sev, n) in rows {
        if let Some(c) = map.get_mut(&d) {
            match sev.as_str() {
                "info" => c.info += n,
                "warning" => c.warning += n,
                "fault" => c.fault += n,
                _ => {}
            }
        }
    }
    Ok(Json(map.into_values().collect()))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/events", get(list))
        .route("/events/active", get(active))
        .route("/events/summary", get(summary))
        .route("/events/daily", get(daily))
        .route("/events/ack-all", post(ack_all))
        .route("/events/rules", get(get_rules).put(put_rules))
        .route("/events/config", get(get_config).put(put_config))
        .route("/events/{id}/ack", post(ack))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_and_lists() {
        assert_eq!(like_escape("50%_a\\"), "50\\%\\_a\\\\");
        assert_eq!(
            list_param(&Some(" info, fault ,".into())),
            Some(vec!["info".to_string(), "fault".to_string()])
        );
        assert_eq!(list_param(&Some(" ,".into())), None);
        assert_eq!(list_param(&None), None);
    }
}
