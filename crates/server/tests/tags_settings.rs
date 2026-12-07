mod support;

use serde_json::json;

#[tokio::test]
async fn tag_crud_and_validation() {
    let yaml = concat!(env!("CARGO_MANIFEST_DIR"), "/../../registers.yaml");
    // DELETE consults registers.yaml (seeded keys); point the config at it.
    std::env::set_var("REGISTERS_FILE", yaml);
    let Some(t) = support::setup().await else {
        return;
    };

    // get by id and by key
    let (s, pv) = t.get("/api/tags/pv_power").await;
    assert_eq!(s, 200, "{pv}");
    assert_eq!(pv["user_modified"], false);
    let id = pv["id"].as_i64().unwrap();
    let (s, by_id) = t.get(&format!("/api/tags/{id}")).await;
    assert_eq!(s, 200);
    assert_eq!(by_id["key"], "pv_power");
    assert_eq!(t.get("/api/tags/nope").await.0, 404);
    assert_eq!(t.get("/api/tags/999999").await.0, 404);

    // enabled-only change does not mark the row user-modified
    let path = format!("/api/tags/{id}");
    let (s, b) = t.call("PUT", &path, Some(json!({"enabled": false}))).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["enabled"], false);
    assert_eq!(b["user_modified"], false);

    // invalid patches
    for bad in [
        json!({"kind": "bogus"}),
        json!({"dtype": "f32"}),
        json!({"fc": 2}),
        json!({"address": -1}),
        json!({"address": 70000}),
        json!({"address": 65535}),
        json!({"scale": 0}),
        json!({"name": "  "}),
        json!({"scale": "x"}),
    ] {
        let (s, b) = t.call("PUT", &path, Some(bad.clone())).await;
        assert_eq!(s, 400, "{bad} -> {b}");
        assert!(b["error"].is_string());
    }

    // a real edit marks the row and survives re-seeding; enabled is preserved too
    let (s, b) = t
        .call(
            "PUT",
            &path,
            Some(json!({"name": "My PV", "scale": 0.2, "kind": "gauge", "unit": "W"})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["name"], "My PV");
    assert_eq!(b["user_modified"], true);
    common::db::seed_tags(&t.pool, yaml).await.unwrap();
    let (_, b) = t.get(&path).await;
    assert_eq!(b["name"], "My PV");
    assert_eq!(b["scale"], 0.2);
    assert_eq!(b["enabled"], false);

    // handing it back to yaml restores the catalog definition on next seed
    let (s, _) = t
        .call("PUT", &path, Some(json!({"user_modified": false})))
        .await;
    assert_eq!(s, 200);
    common::db::seed_tags(&t.pool, yaml).await.unwrap();
    let (_, b) = t.get(&path).await;
    assert_eq!(b["name"], "Solar DC Power");
    assert_eq!(b["enabled"], false);

    // create
    let new = json!({"key": "my_reg", "name": "My Register", "address": 1100, "dtype": "i32", "scale": 0.1, "unit": "W"});
    let (s, b) = t.call("POST", "/api/tags", Some(new.clone())).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["fc"], 4);
    assert_eq!(b["source"], "modbus");
    assert_eq!(b["verified"], false);
    assert_eq!(b["grp"], "custom");
    let new_id = b["id"].as_i64().unwrap();
    // duplicate key
    let (s, b) = t.call("POST", "/api/tags", Some(new)).await;
    assert_eq!(s, 400, "{b}");
    // invalid creates
    for bad in [
        json!({"key": "Bad Key", "name": "x", "address": 1, "dtype": "u16"}),
        json!({"key": "1abc", "name": "x", "address": 1, "dtype": "u16"}),
        json!({"key": "ok_key", "name": "x", "address": 1, "dtype": "u64"}),
        json!({"key": "ok_key", "name": "x", "address": 1, "dtype": "u16", "fc": 1}),
        json!({"key": "ok_key", "name": "x", "address": 1, "dtype": "u16", "kind": "x"}),
        json!({"key": "ok_key", "name": "", "address": 1, "dtype": "u16"}),
        json!({"key": "ok_key", "name": "x", "dtype": "u16"}),
    ] {
        let (s, b) = t.call("POST", "/api/tags", Some(bad.clone())).await;
        assert_eq!(s, 400, "{bad} -> {b}");
    }

    // delete: custom tag goes; seeded tag needs force
    let (s, _) = t.call("DELETE", &format!("/api/tags/{new_id}"), None).await;
    assert_eq!(s, 200);
    assert_eq!(t.get(&format!("/api/tags/{new_id}")).await.0, 404);
    let (s, b) = t.call("DELETE", "/api/tags/gen_total", None).await;
    assert_eq!(s, 400, "{b}");
    let (s, _) = t
        .call("DELETE", "/api/tags/gen_total?force=true", None)
        .await;
    assert_eq!(s, 200);
    assert_eq!(t.get("/api/tags/gen_total").await.0, 404);

    // list carries user_modified
    let (_, list) = t.get("/api/tags").await;
    assert!(list[0].get("user_modified").is_some());
}

#[tokio::test]
async fn settings_validation_and_test_read() {
    let Some(t) = support::setup().await else {
        return;
    };
    let ok =
        json!({"host": "", "port": 502, "unit_id": 1, "poll_interval_s": 5.0, "simulator": true});
    let (s, b) = t
        .call("PUT", "/api/settings/modbus", Some(ok.clone()))
        .await;
    assert_eq!(s, 200, "{b}");
    let (_, b) = t.get("/api/settings/modbus").await;
    assert_eq!(b, ok);

    for bad in [
        json!({"host": "", "port": 502, "unit_id": 1, "poll_interval_s": 5.0, "simulator": false}),
        json!({"host": "bad host", "port": 502, "unit_id": 1, "poll_interval_s": 5.0, "simulator": false}),
        json!({"host": "10.0.0.2", "port": 0, "unit_id": 1, "poll_interval_s": 5.0, "simulator": false}),
        json!({"host": "10.0.0.2", "port": 70000, "unit_id": 1, "poll_interval_s": 5.0, "simulator": false}),
        json!({"host": "10.0.0.2", "port": 502, "unit_id": 0, "poll_interval_s": 5.0, "simulator": false}),
        json!({"host": "10.0.0.2", "port": 502, "unit_id": 248, "poll_interval_s": 5.0, "simulator": false}),
        json!({"host": "10.0.0.2", "port": 502, "unit_id": 1, "poll_interval_s": 0.5, "simulator": false}),
        json!({"host": "10.0.0.2"}),
    ] {
        let (s, b) = t
            .call("PUT", "/api/settings/modbus", Some(bad.clone()))
            .await;
        assert_eq!(s, 400, "{bad} -> {b}");
    }

    // no host configured -> clean 400
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"tag_id": "pv_power"})),
        )
        .await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("host"));
    assert_eq!(
        t.call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"tag_id": "nope"}))
        )
        .await
        .0,
        404
    );
    // bad request shapes
    for bad in [
        json!({}),
        json!({"address": 1, "count": 0}),
        json!({"address": 1, "count": 126}),
        json!({"address": 1, "fc": 6}),
    ] {
        let (s, b) = t
            .call("POST", "/api/modbus/test-read", Some(bad.clone()))
            .await;
        assert_eq!(s, 400, "{bad} -> {b}");
    }

    // unreachable inverter -> clean 400 (closed port on localhost refuses immediately)
    let unreachable = json!({"host": "127.0.0.1", "port": 1, "unit_id": 1, "poll_interval_s": 5.0, "simulator": true});
    let (s, _) = t
        .call("PUT", "/api/settings/modbus", Some(unreachable))
        .await;
    assert_eq!(s, 200);
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"address": 0, "count": 2, "fc": 4})),
        )
        .await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("127.0.0.1:1"), "{b}");

    let (s, _) = t.get("/api/collector/status").await;
    assert_eq!(s, 200);
}

/// Fake inverter: input register N holds the value N; holding registers raise an exception.
#[derive(Clone)]
struct FakeInverter;

impl tokio_modbus::server::Service for FakeInverter {
    type Request = tokio_modbus::Request<'static>;
    type Response = tokio_modbus::Response;
    type Exception = tokio_modbus::ExceptionCode;
    type Future = std::future::Ready<Result<Self::Response, Self::Exception>>;

    fn call(&self, req: Self::Request) -> Self::Future {
        std::future::ready(match req {
            tokio_modbus::Request::ReadInputRegisters(addr, n) => Ok(
                tokio_modbus::Response::ReadInputRegisters((addr..addr + n).collect()),
            ),
            _ => Err(tokio_modbus::ExceptionCode::IllegalDataAddress),
        })
    }
}

#[tokio::test]
async fn test_read_against_fake_inverter() {
    let Some(t) = support::setup().await else {
        return;
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        let server = tokio_modbus::server::tcp::Server::new(listener);
        let on_connected = |stream, addr| async move {
            tokio_modbus::server::tcp::accept_tcp_connection(stream, addr, |_| {
                Ok(Some(FakeInverter))
            })
        };
        let _ = server.serve(&on_connected, |_| {}).await;
    });
    // simulator stays on: test-read still uses the configured host
    let cfg = json!({"host": "127.0.0.1", "port": port, "unit_id": 1, "poll_interval_s": 5.0, "simulator": true});
    assert_eq!(
        t.call("PUT", "/api/settings/modbus", Some(cfg)).await.0,
        200
    );

    // pv_power: u32 at address 1, scale 0.1 -> words [1, 2] -> 65538 * 0.1
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"tag_id": "pv_power"})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["words"], json!([1, 2]));
    assert_eq!(b["raw"], 65538.0);
    assert!((b["value"].as_f64().unwrap() - 6553.8).abs() < 1e-6);

    // raw block read
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"address": 1000, "count": 3, "fc": 4})),
        )
        .await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["words"], json!([1000, 1001, 1002]));
    assert!(b["value"].is_null());

    // Modbus exception -> clean 400
    let (s, b) = t
        .call(
            "POST",
            "/api/modbus/test-read",
            Some(json!({"address": 1044, "fc": 3, "dtype": "u16"})),
        )
        .await;
    assert_eq!(s, 400, "{b}");
    assert!(b["error"].as_str().unwrap().contains("exception"), "{b}");
}
