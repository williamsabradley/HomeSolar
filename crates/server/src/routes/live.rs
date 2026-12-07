//! Unit 8 (live view): latest value per tag, and a WebSocket that pushes new values as they arrive.
//!
//! `GET /live/ws` (behind the login middleware) sends `{type:"snapshot", values, status}` on
//! connect, then `{type:"update", values:[changed], status}` whenever `tag_latest` or the
//! collector status changes. One shared broadcaster task polls a cheap change signature once a
//! second for all clients (it only runs while at least one client is connected).
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    response::Response,
    routing::get,
    Json, Router,
};
use axum_extra::extract::cookie::SignedCookieJar;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use tokio::{sync::broadcast, task::JoinHandle};

use crate::{AppError, AppResult, AppState};

#[derive(Serialize, sqlx::FromRow, Clone, Debug)]
pub struct Latest {
    pub tag_id: i32,
    pub key: String,
    pub name: String,
    pub unit: String,
    pub ts: chrono::DateTime<chrono::Utc>,
    pub value: f64,
}

pub async fn fetch_latest(pool: &sqlx::PgPool) -> sqlx::Result<Vec<Latest>> {
    sqlx::query_as(
        "SELECT l.tag_id, t.key, t.name, t.unit, l.ts, l.value FROM tag_latest l JOIN tags t ON t.id = l.tag_id ORDER BY t.grp, t.address",
    )
    .fetch_all(pool)
    .await
}

async fn latest(State(st): State<AppState>) -> AppResult<Json<Vec<Latest>>> {
    Ok(Json(fetch_latest(&st.pool).await?))
}

/// How often the broadcaster checks for new data.
const POLL: Duration = Duration::from_secs(1);
/// Server → client keepalive: a WS ping plus a `{type:"ping"}` text frame (browsers cannot see
/// WS pings, so the text frame lets the client detect a dead connection).
const PING: Duration = Duration::from_secs(20);
/// A client that has not answered a ping (any frame counts) for this long is dropped.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(60);
/// A send that takes longer than this means the client is stuck; drop it.
const SEND_TIMEOUT: Duration = Duration::from_secs(10);

/// Shared broadcaster for all WebSocket clients. Started lazily by the first client and stopped
/// when the last one leaves.
#[derive(Default)]
pub struct LiveHub {
    inner: Mutex<Option<Running>>,
}

/// The broadcaster's channel and task.
type Running = (broadcast::Sender<Arc<str>>, JoinHandle<()>);

impl LiveHub {
    /// Subscribe to updates, starting the broadcaster task if it is not running.
    pub fn subscribe(self: &Arc<Self>, pool: &PgPool) -> broadcast::Receiver<Arc<str>> {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((tx, task)) = g.as_ref() {
            if !task.is_finished() {
                return tx.subscribe();
            }
        }
        let (tx, rx) = broadcast::channel(32);
        let task = tokio::spawn(broadcaster(self.clone(), pool.clone(), tx.clone()));
        *g = Some((tx, task));
        rx
    }

    /// Send a message to every connected client (no-op when nobody is connected). Used by
    /// unit 10 to push `{type:"event", event}` messages.
    pub fn publish(&self, msg: Arc<str>) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((tx, _)) = g.as_ref() {
            let _ = tx.send(msg);
        }
    }

    /// Called by the broadcaster: stop (returns true) when nobody is listening. Checked under the
    /// lock so a concurrent `subscribe` either sees the running task or starts a new one.
    fn idle_stop(&self, tx: &broadcast::Sender<Arc<str>>) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if tx.receiver_count() > 0 {
            return false;
        }
        if matches!(g.as_ref(), Some((cur, _)) if cur.same_channel(tx)) {
            *g = None;
        }
        true
    }
}

/// Cheap change signature: a digest of every `tag_latest` row (id, ts, value) and the collector
/// status row's `updated_at`. Computed in the DB, so only two short values cross the wire.
type Signature = (Option<String>, Option<chrono::DateTime<chrono::Utc>>);

async fn signature(pool: &PgPool) -> sqlx::Result<Signature> {
    sqlx::query_as(
        "SELECT (SELECT md5(string_agg(tag_id::text || '|' || ts::text || '|' || value::text, ',' ORDER BY tag_id))
                   FROM tag_latest),
                (SELECT updated_at FROM settings WHERE key = $1)",
    )
    .bind(common::settings::COLLECTOR_STATUS)
    .fetch_one(pool)
    .await
}

async fn collector_status(pool: &PgPool) -> Value {
    common::settings::get::<Value>(pool, common::settings::COLLECTOR_STATUS)
        .await
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
}

fn message(kind: &str, values: &[Latest], status: &Value) -> Arc<str> {
    serde_json::json!({ "type": kind, "values": values, "status": status })
        .to_string()
        .into()
}

/// Full snapshot message for a newly connected (or lagging) client.
async fn snapshot(pool: &PgPool) -> sqlx::Result<Arc<str>> {
    let values = fetch_latest(pool).await?;
    Ok(message("snapshot", &values, &collector_status(pool).await))
}

fn update_message(values: &[Latest], removed: &[String], status: &Value) -> Arc<str> {
    serde_json::json!({ "type": "update", "values": values, "removed": removed, "status": status })
        .to_string()
        .into()
}

/// tag_id → (key, ts, value bits) of the rows last broadcast.
type Seen = HashMap<i32, (String, chrono::DateTime<chrono::Utc>, u64)>;

fn seen_of(rows: &[Latest]) -> Seen {
    rows.iter()
        .map(|r| (r.tag_id, (r.key.clone(), r.ts, r.value.to_bits())))
        .collect()
}

/// Rows whose (key, ts, value) differ from `seen`, and the keys of rows that disappeared.
fn changed(rows: Vec<Latest>, seen: &Seen) -> (Vec<Latest>, Vec<String>) {
    let present: std::collections::HashSet<i32> = rows.iter().map(|r| r.tag_id).collect();
    let mut removed: Vec<String> = seen
        .iter()
        .filter(|(id, _)| !present.contains(id))
        .map(|(_, (k, _, _))| k.clone())
        .collect();
    removed.sort();
    let diff = rows
        .into_iter()
        .filter(|r| {
            seen.get(&r.tag_id)
                .is_none_or(|(k, ts, v)| k != &r.key || *ts != r.ts || *v != r.value.to_bits())
        })
        .collect();
    (diff, removed)
}

async fn broadcaster(hub: Arc<LiveHub>, pool: PgPool, tx: broadcast::Sender<Arc<str>>) {
    let mut sig: Option<Signature> = None;
    let mut seen: Option<Seen> = None;
    let mut tick = tokio::time::interval(POLL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if hub.idle_stop(&tx) {
            return;
        }
        let s = match signature(&pool).await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("live: change check failed: {e}");
                continue;
            }
        };
        if sig.as_ref() == Some(&s) {
            continue;
        }
        let rows = match fetch_latest(&pool).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("live: fetching latest values failed: {e}");
                continue;
            }
        };
        let new_seen = seen_of(&rows);
        // The first pass sends every row: the first client's snapshot may predate this baseline,
        // and clients merge updates by ts, so the duplicate is harmless.
        let (diff, removed) = changed(rows, seen.as_ref().unwrap_or(&Seen::new()));
        let status_changed = sig.as_ref().map(|p| p.1) != Some(s.1);
        sig = Some(s);
        seen = Some(new_seen);
        if diff.is_empty() && removed.is_empty() && !status_changed {
            continue;
        }
        let status = collector_status(&pool).await;
        let _ = tx.send(update_message(&diff, &removed, &status));
    }
}

async fn ws(
    State(st): State<AppState>,
    jar: SignedCookieJar,
    upgrade: WebSocketUpgrade,
) -> AppResult<Response> {
    // The route is behind `require_auth`; check again so the upgrade can never skip it.
    if crate::auth::session_user(&jar).is_none() {
        return Err(AppError::Unauthorized);
    }
    Ok(upgrade.on_upgrade(move |socket| client(st, socket)))
}

async fn send(socket: &mut WebSocket, msg: Message) -> bool {
    matches!(
        tokio::time::timeout(SEND_TIMEOUT, socket.send(msg)).await,
        Ok(Ok(()))
    )
}

async fn client(st: AppState, mut socket: WebSocket) {
    // Subscribe before reading the snapshot so nothing between the two is missed.
    let mut rx = st.live.subscribe(&st.pool);
    match snapshot(&st.pool).await {
        Ok(m) => {
            if !send(&mut socket, Message::Text(m.as_ref().into())).await {
                return;
            }
        }
        Err(e) => {
            tracing::warn!("live ws: snapshot failed: {e}");
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
    }
    let mut ping = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
    let mut last_seen = tokio::time::Instant::now();
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let out = match msg {
                    Ok(m) => m,
                    // Missed updates: resend everything.
                    Err(broadcast::error::RecvError::Lagged(_)) => match snapshot(&st.pool).await {
                        Ok(m) => m,
                        Err(_) => break,
                    },
                    Err(broadcast::error::RecvError::Closed) => {
                        // Broadcaster stopped (e.g. raced with the last client leaving): resubscribe.
                        rx = st.live.subscribe(&st.pool);
                        continue;
                    }
                };
                if !send(&mut socket, Message::Text(out.as_ref().into())).await {
                    break;
                }
            }
            incoming = socket.recv() => match incoming {
                None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break,
                Some(Ok(Message::Text(t))) => {
                    last_seen = tokio::time::Instant::now();
                    let is_ping = serde_json::from_str::<Value>(t.as_str())
                        .is_ok_and(|v| v["type"] == "ping");
                    if is_ping
                        && !send(&mut socket, Message::Text(r#"{"type":"pong"}"#.into())).await
                    {
                        break;
                    }
                }
                // Pong, ping (answered automatically) or binary: the client is alive.
                Some(Ok(_)) => last_seen = tokio::time::Instant::now(),
            },
            _ = ping.tick() => {
                if last_seen.elapsed() > CLIENT_TIMEOUT {
                    break;
                }
                if !send(&mut socket, Message::Ping(Vec::new().into())).await
                    || !send(&mut socket, Message::Text(r#"{"type":"ping"}"#.into())).await
                {
                    break;
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(2), socket.send(Message::Close(None))).await;
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/live/latest", get(latest))
        .route("/live/ws", get(ws))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i32, ts: i64, v: f64) -> Latest {
        Latest {
            tag_id: id,
            key: format!("k{id}"),
            name: String::new(),
            unit: String::new(),
            ts: chrono::DateTime::from_timestamp(ts, 0).unwrap(),
            value: v,
        }
    }

    #[test]
    fn diff_by_ts_and_value() {
        let seen = seen_of(&[row(1, 10, 1.0), row(2, 10, 2.0), row(3, 10, 3.0)]);
        let now = vec![
            row(1, 10, 1.0),
            row(2, 11, 2.0),
            row(3, 10, 3.5),
            row(4, 11, 0.0),
        ];
        let (diff, removed) = changed(now, &seen);
        let ids: Vec<i32> = diff.iter().map(|r| r.tag_id).collect();
        assert_eq!(ids, vec![2, 3, 4]);
        assert!(removed.is_empty());
        // Deleted rows are reported by key.
        let (diff, removed) = changed(vec![row(1, 10, 1.0)], &seen);
        assert!(diff.is_empty());
        assert_eq!(removed, vec!["k2".to_string(), "k3".to_string()]);
        // First pass (empty baseline): everything.
        assert_eq!(changed(vec![row(1, 10, 1.0)], &Seen::new()).0.len(), 1);
    }
}
