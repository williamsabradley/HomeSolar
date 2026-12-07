mod support;

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest, Message};

/// Serve the test app on an ephemeral port (WebSocket upgrades need a real connection).
async fn serve(t: &support::TestApp) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = t.app.clone();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Next JSON text message other than keepalives, within `secs`.
async fn next_json(ws: &mut Ws, secs: u64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("timed out waiting for a websocket message")
            .expect("websocket closed")
            .expect("websocket error");
        if let Message::Text(t) = msg {
            let v: Value = serde_json::from_str(t.as_str()).unwrap();
            if v["type"] != "ping" && v["type"] != "pong" {
                return v;
            }
        }
    }
}

async fn tag_id(t: &support::TestApp, key: &str) -> i32 {
    sqlx::query_scalar("SELECT id FROM tags WHERE key = $1")
        .bind(key)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

/// Write one poll the way the collector does: samples + tag_latest upsert.
async fn write_poll(
    t: &support::TestApp,
    values: &[(&str, f64)],
    ts: chrono::DateTime<chrono::Utc>,
) {
    for (key, v) in values {
        let id = tag_id(t, key).await;
        sqlx::query("INSERT INTO samples (ts, tag_id, value) VALUES ($1, $2, $3)")
            .bind(ts)
            .bind(id)
            .bind(v)
            .execute(&t.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tag_latest (tag_id, ts, value) VALUES ($1, $2, $3)
             ON CONFLICT (tag_id) DO UPDATE SET ts = EXCLUDED.ts, value = EXCLUDED.value",
        )
        .bind(id)
        .bind(ts)
        .bind(v)
        .execute(&t.pool)
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn live_websocket_snapshot_and_updates() {
    let Some(t) = support::setup().await else {
        return;
    };
    let t0 = chrono::Utc::now() - chrono::Duration::seconds(10);
    write_poll(&t, &[("pv_power", 1000.0), ("load_power", 400.0)], t0).await;
    common::settings::set(
        &t.pool,
        common::settings::COLLECTOR_STATUS,
        &serde_json::json!({"connected": true, "simulator": true, "last_poll": t0}),
    )
    .await
    .unwrap();

    let addr = serve(&t).await;
    let url = format!("ws://{addr}/api/live/ws");

    // Without the session cookie the upgrade is refused with 401.
    match tokio_tungstenite::connect_async(url.as_str()).await {
        Err(tungstenite::Error::Http(res)) => assert_eq!(res.status(), 401),
        Err(e) => panic!("unexpected error {e}"),
        Ok(_) => panic!("unauthenticated websocket upgrade was accepted"),
    }
    // A forged (unsigned) cookie is refused too.
    let mut req = url.as_str().into_client_request().unwrap();
    req.headers_mut()
        .insert("cookie", "hs_session=admin|9999999999".parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Err(tungstenite::Error::Http(res)) => assert_eq!(res.status(), 401),
        Err(e) => panic!("unexpected error {e}"),
        Ok(_) => panic!("forged cookie accepted"),
    }

    // Logged in: snapshot first.
    let mut req = url.as_str().into_client_request().unwrap();
    req.headers_mut()
        .insert("cookie", t.cookie.parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let snap = next_json(&mut ws, 10).await;
    assert_eq!(snap["type"], "snapshot", "{snap}");
    assert_eq!(snap["status"]["simulator"], true, "{snap}");
    let vals = snap["values"].as_array().unwrap();
    let pv = vals
        .iter()
        .find(|v| v["key"] == "pv_power")
        .expect("pv_power");
    assert_eq!(pv["value"], 1000.0);
    assert_eq!(vals.len(), 2);

    // A second client shares the same broadcaster.
    let mut req = url.as_str().into_client_request().unwrap();
    req.headers_mut()
        .insert("cookie", t.cookie.parse().unwrap());
    let (mut ws2, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    assert_eq!(next_json(&mut ws2, 10).await["type"], "snapshot");

    // Let the broadcaster take its baseline, then write a new poll: only changed rows are pushed.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let t1 = chrono::Utc::now();
    write_poll(&t, &[("pv_power", 1234.5)], t1).await;
    for w in [&mut ws, &mut ws2] {
        // Skip the broadcaster's first pass (it re-sends every row once).
        let up = loop {
            let up = next_json(w, 10).await;
            assert_eq!(up["type"], "update", "{up}");
            if up["values"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["value"] == 1234.5)
            {
                break up;
            }
        };
        assert_eq!(up["type"], "update", "{up}");
        let vals = up["values"].as_array().unwrap();
        assert_eq!(vals.len(), 1, "{up}");
        assert_eq!(vals[0]["key"], "pv_power");
        assert_eq!(vals[0]["value"], 1234.5);
        assert_eq!(up["status"]["connected"], true);
    }

    // A status-only change (collector lost the connection) is pushed with no values.
    common::settings::set(
        &t.pool,
        common::settings::COLLECTOR_STATUS,
        &serde_json::json!({"connected": false, "simulator": false, "last_error": "timeout"}),
    )
    .await
    .unwrap();
    let up = next_json(&mut ws, 10).await;
    assert_eq!(up["type"], "update", "{up}");
    assert_eq!(up["values"].as_array().unwrap().len(), 0);
    assert_eq!(up["status"]["last_error"], "timeout");

    // Text ping → pong.
    ws.send(Message::Text(r#"{"type":"ping"}"#.into()))
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let m = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("no pong")
            .unwrap()
            .unwrap();
        if let Message::Text(t) = m {
            if t.as_str().contains("pong") {
                break;
            }
        }
    }

    // Clean close; the other client keeps receiving.
    ws.close(None).await.unwrap();
    let t2 = chrono::Utc::now();
    write_poll(&t, &[("load_power", 555.0)], t2).await;
    let up = loop {
        // ws2 first sees the status-only update from above.
        let up = next_json(&mut ws2, 10).await;
        if !up["values"].as_array().unwrap().is_empty() {
            break up;
        }
    };
    assert_eq!(up["values"][0]["key"], "load_power", "{up}");
    ws2.close(None).await.unwrap();
}

#[tokio::test]
async fn overview_dashboard_seeded() {
    let Some(t) = support::setup().await else {
        return;
    };
    let (s, list) = t.get("/api/dashboards").await;
    assert_eq!(s, 200, "{list}");
    let ov = list
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["slug"] == "overview")
        .expect("overview dashboard");
    assert_eq!(ov["title"], "Overview");
    assert_eq!(ov["position"], 0);
    let widgets = ov["widgets"].as_array().unwrap();
    let types: Vec<&str> = widgets
        .iter()
        .map(|w| w["type"].as_str().unwrap())
        .collect();
    for ty in ["sankey", "stat", "gauge", "line", "bar", "table"] {
        assert!(types.contains(&ty), "{types:?}");
    }
    // Every referenced tag exists, and the grid fits 12 columns.
    let keys: Vec<String> = sqlx::query_scalar("SELECT key FROM tags")
        .fetch_all(&t.pool)
        .await
        .unwrap();
    for w in widgets {
        for k in w["tags"].as_array().unwrap() {
            assert!(
                keys.iter().any(|x| x == k.as_str().unwrap()),
                "unknown tag {k}"
            );
        }
        assert!(
            w["x"].as_i64().unwrap() + w["w"].as_i64().unwrap() <= 12,
            "{w}"
        );
        for f in ["id", "title", "options"] {
            assert!(!w[f].is_null(), "{w}");
        }
    }
}
