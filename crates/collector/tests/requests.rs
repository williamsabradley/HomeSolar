//! Unit 12: device requests (verify / scan / read) executed by the collector, against the
//! in-process fake Modbus server and the simulator. The DB-backed test (queue claim, result
//! storage, tag columns) is skipped without DATABASE_URL.
use std::time::Duration;

use collector::fake::{self, Registers, State};
use collector::modbus::{Backoff, Client, Options};
use collector::poller::{Poller, Target};
use collector::requests::{self, Device, Request};
use collector::simulator::Simulator;
use common::registers::Tag;
use serde_json::{json, Value};
use tokio::net::TcpListener;

#[allow(clippy::too_many_arguments)]
fn tag(
    id: i32,
    key: &str,
    grp: &str,
    fc: i16,
    address: i32,
    dtype: &str,
    scale: f64,
    unit: &str,
) -> Tag {
    Tag {
        id,
        key: key.into(),
        name: key.into(),
        grp: grp.into(),
        address,
        fc,
        dtype: dtype.into(),
        scale,
        unit: unit.into(),
        kind: "gauge".into(),
        enabled: id != 6,
        verified: true,
        description: String::new(),
        source: "modbus".into(),
        expression: None,
    }
}

fn opts() -> Options {
    Options {
        timeout: Duration::from_millis(400),
        request_delay: Duration::from_millis(2),
    }
}

fn tags() -> Vec<Tag> {
    vec![
        tag(1, "status", "essential", 4, 0, "u16", 1.0, ""),
        tag(2, "pv_power", "essential", 4, 1, "u32", 0.1, "W"),
        tag(3, "pv1_voltage", "pv", 4, 3, "u16", 0.1, "V"),
        tag(4, "na", "pv", 4, 4, "u16", 0.1, "A"),
        tag(5, "freq", "grid", 3, 0, "u16", 0.01, "Hz"),
        // disabled, in the battery group, reads 0
        tag(6, "battery_soc", "battery", 4, 10, "u16", 1.0, "%"),
        // not served by the device -> illegal data address
        tag(7, "missing", "grid", 4, 500, "u16", 1.0, "V"),
    ]
}

/// Input 0..=12 (with an uncatalogued non-zero word at 11), holding 0..=1.
fn registers() -> Registers {
    let mut r = Registers::default();
    r.input.extend([
        (0, 1),
        (1, 0x0001),
        (2, 0x86A0), // 100000 * 0.1 = 10000 W
        (3, 3605),   // 360.5 V
        (4, 0xFFFF), // sentinel
        (5, 0),
        (6, 0),
        (7, 0),
        (8, 0),
        (9, 0),
        (10, 0),
        (11, 777),
        (12, 0),
    ]);
    r.holding.extend([(0, 5001), (1, 9)]);
    r
}

async fn serve(regs: Registers) -> (u16, State) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = State::new(regs);
    fake::spawn(listener, state.clone());
    (port, state)
}

fn req(kind: &str, params: Value) -> Request {
    Request {
        id: 1,
        kind: kind.into(),
        params,
    }
}

fn by_key<'a>(res: &'a Value, key: &str) -> &'a Value {
    res["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["key"] == key)
        .unwrap_or_else(|| panic!("no result for {key}"))
}

#[tokio::test]
async fn verify_scan_read_against_fake_device() {
    let (port, _state) = serve(registers()).await;
    let mut client = Client::connect("127.0.0.1", port, 1, opts()).await.unwrap();
    let tags = tags();
    let mut dev = Device::Real(&mut client);

    // verify: every tag read individually
    let out = requests::execute(&mut dev, &req("verify", json!({})), &tags).await;
    assert!(out.conn_lost.is_none());
    let res = out.result.clone().unwrap();
    assert_eq!(res["simulated"], false);
    assert_eq!(res["total"], 7);
    assert_eq!(res["ok"], 6);
    assert_eq!(res["failed"], 1);
    let pv = by_key(&res, "pv_power");
    assert_eq!(pv["ok"], true);
    assert_eq!(pv["raw"], json!([1, 0x86A0]));
    assert!((pv["value"].as_f64().unwrap() - 10000.0).abs() < 1e-6);
    assert_eq!(pv["warnings"], json!([]));
    let v = by_key(&res, "pv1_voltage");
    assert!((v["value"].as_f64().unwrap() - 360.5).abs() < 1e-9);
    let freq = by_key(&res, "freq");
    assert_eq!(freq["fc"], 3);
    assert!((freq["value"].as_f64().unwrap() - 50.01).abs() < 1e-9);
    // plausibility warnings
    assert!(by_key(&res, "na")["warnings"][0]
        .as_str()
        .unwrap()
        .contains("sentinel"));
    let soc = by_key(&res, "battery_soc");
    assert_eq!(soc["enabled"], false);
    assert!(soc["warnings"][0].as_str().unwrap().contains("battery"));
    // illegal address -> per-tag error, the rest still read
    let missing = by_key(&res, "missing");
    assert_eq!(missing["ok"], false);
    assert!(
        missing["error"]
            .as_str()
            .unwrap()
            .contains("Illegal data address"),
        "{missing}"
    );
    assert_eq!(res["warnings"], 2);
    // persisted per-tag outcomes
    assert_eq!(out.tests.len(), 7);
    let t = out.tests.iter().find(|t| t.tag_id == 2).unwrap();
    assert!(t.ok);
    assert_eq!(t.raw, vec![1, 0x86A0]);
    assert!(!out.tests.iter().find(|t| t.tag_id == 7).unwrap().ok);

    // scan: words plus non-zero addresses no tag covers
    let out = requests::execute(
        &mut dev,
        &req("scan", json!({"fc": 4, "start": 0, "count": 13})),
        &tags,
    )
    .await;
    let res = out.result.unwrap();
    assert_eq!(res["words"].as_array().unwrap().len(), 13);
    assert_eq!(res["uncatalogued"], json!([{"address": 11, "value": 777}]));
    // scan beyond the served range -> exception error
    let out = requests::execute(
        &mut dev,
        &req("scan", json!({"fc": 4, "start": 0, "count": 20})),
        &tags,
    )
    .await;
    let err = out.result.unwrap_err();
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("Illegal data address"),
        "{err}"
    );
    assert!(out.conn_lost.is_none());
    // invalid scan params
    for bad in [
        json!({"fc": 6, "start": 0, "count": 1}),
        json!({"fc": 4, "start": 0, "count": 126}),
        json!({"fc": 4, "start": 0, "count": 0}),
        json!({"fc": 4, "start": 65535, "count": 2}),
        json!({"fc": 4}),
        json!({"fc": 4, "start": -1}),
    ] {
        let out = requests::execute(&mut dev, &req("scan", bad.clone()), &tags).await;
        assert!(out.result.is_err(), "{bad}");
    }

    // read by address and by tag (id or key)
    let out = requests::execute(
        &mut dev,
        &req("read", json!({"fc": 3, "address": 0, "count": 2})),
        &tags,
    )
    .await;
    assert_eq!(out.result.unwrap()["words"], json!([5001, 9]));
    for id in [json!("pv_power"), json!(2)] {
        let out = requests::execute(&mut dev, &req("read", json!({ "tag_id": id })), &tags).await;
        let r = out.result.unwrap();
        assert_eq!(
            (r["fc"].clone(), r["address"].clone(), r["count"].clone()),
            (json!(4), json!(1), json!(2))
        );
        assert_eq!(r["words"], json!([1, 0x86A0]));
    }
    let out = requests::execute(&mut dev, &req("read", json!({"tag_id": "nope"})), &tags).await;
    assert!(out.result.unwrap_err()["error"]
        .as_str()
        .unwrap()
        .contains("unknown"));
    let out = requests::execute(
        &mut dev,
        &req("read", json!({"fc": 4, "address": 500})),
        &tags,
    )
    .await;
    let err = out.result.unwrap_err();
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("Illegal data address"),
        "{err}"
    );

    let out = requests::execute(&mut dev, &req("bogus", json!({})), &tags).await;
    assert!(out.result.is_err());
}

#[tokio::test]
async fn hung_device_reports_lost_connection() {
    let (port, state) = serve(registers()).await;
    let target = Target {
        simulator: false,
        host: "127.0.0.1".into(),
        port,
        unit_id: 1,
        opts: opts(),
    };
    let mut poller = Poller::with_parts(
        Simulator::with_seed(chrono_tz::UTC, 1),
        Backoff::new(Duration::from_millis(300), Duration::from_millis(600)),
    );
    let tags = tags();
    // Works through the poller's connection.
    let out = requests::run(
        &mut poller,
        &target,
        &req("read", json!({"tag_id": "status"})),
        &tags,
    )
    .await;
    assert_eq!(out.result.unwrap()["words"], json!([1]));
    assert!(poller.connected());

    state.set_mute(true);
    let out = requests::run(&mut poller, &target, &req("verify", json!({})), &tags).await;
    let lost = out.conn_lost.clone().expect("connection lost");
    assert!(lost.contains("timeout"), "{lost}");
    let err = out.result.unwrap_err();
    // Each register that does not answer is recorded and the connection re-opened; after
    // VERIFY_MAX_TIMEOUTS of them the verify gives up.
    let msg = err["error"].as_str().unwrap();
    assert!(
        msg.contains("giving up") && msg.contains("after 3 of 7"),
        "{err}"
    );
    assert_eq!(out.tests.len(), requests::VERIFY_MAX_TIMEOUTS);
    assert!(out
        .tests
        .iter()
        .all(|t| !t.ok && t.error.as_deref().unwrap().starts_with("no answer")));
    poller.request_failed(&lost);
    assert!(!poller.connected());

    // While backing off, requests fail fast with the reason.
    let out = requests::run(
        &mut poller,
        &target,
        &req("read", json!({"tag_id": "status"})),
        &tags,
    )
    .await;
    let err = out.result.unwrap_err();
    assert!(
        err["error"].as_str().unwrap().contains("not connected"),
        "{err}"
    );

    // Recovers after the backoff.
    state.set_mute(false);
    tokio::time::sleep(Duration::from_millis(400)).await;
    let out = requests::run(
        &mut poller,
        &target,
        &req("read", json!({"tag_id": "status"})),
        &tags,
    )
    .await;
    assert_eq!(out.result.unwrap()["words"], json!([1]));
}

#[tokio::test]
async fn simulator_answers_catalog_addresses() {
    let catalog: Vec<Tag> = common::registers::RegisterFile::load(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../registers.yaml"
    ))
    .unwrap()
    .registers
    .into_iter()
    .enumerate()
    .map(|(i, r)| Tag {
        id: i as i32 + 1,
        key: r.key,
        name: r.name,
        grp: r.grp,
        address: r.address as i32,
        fc: r.fc as i16,
        dtype: r.dtype.as_str().into(),
        scale: r.scale,
        unit: r.unit,
        kind: r.kind,
        enabled: r.enabled,
        verified: r.verified,
        description: r.description,
        source: "modbus".into(),
        expression: None,
    })
    .collect();
    let target = Target {
        simulator: true,
        host: String::new(),
        port: 502,
        unit_id: 1,
        opts: opts(),
    };
    let mut poller =
        Poller::with_parts(Simulator::with_seed(chrono_tz::UTC, 3), Backoff::default());
    let out = requests::run(&mut poller, &target, &req("verify", json!({})), &catalog).await;
    let res = out.result.unwrap();
    assert_eq!(res["simulated"], true);
    assert_eq!(res["total"].as_u64().unwrap() as usize, catalog.len());
    assert_eq!(res["failed"], 0);
    let max = by_key(&res, "max_output_power");
    assert!(
        (max["value"].as_f64().unwrap() - 6000.0).abs() < 1e-6,
        "{max}"
    );

    // Unknown addresses read 0, so a scan shows nothing uncatalogued.
    let out = requests::run(
        &mut poller,
        &target,
        &req("scan", json!({"fc": 4, "start": 3000, "count": 125})),
        &catalog,
    )
    .await;
    let res = out.result.unwrap();
    assert_eq!(res["simulated"], true);
    assert_eq!(res["words"].as_array().unwrap().len(), 125);
    assert_eq!(res["uncatalogued"], json!([]));
    let out = requests::run(
        &mut poller,
        &target,
        &req("read", json!({"tag_id": "max_output_power"})),
        &catalog,
    )
    .await;
    let r = out.result.unwrap();
    assert_eq!(r["words"], json!([0, 60000]));
    assert_eq!(r["simulated"], true);
}

/// Queue round trip in a fresh database: claim, execute (simulator and real), store results.
#[tokio::test]
async fn queue_round_trip_in_db() {
    let Ok(base) = std::env::var("DATABASE_URL") else {
        return;
    };
    let (server, _) = base.rsplit_once('/').unwrap();
    let db = format!("hs_c_{}", rand::random::<u32>());
    let admin = sqlx::PgPool::connect(&base).await.unwrap();
    sqlx::query(&format!("CREATE DATABASE {db}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = common::db::connect(&format!("{server}/{db}"), 3)
        .await
        .unwrap();
    common::db::migrate(&pool).await.unwrap();
    common::db::seed_tags(
        &pool,
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../registers.yaml"),
    )
    .await
    .unwrap();

    let enqueue = |kind: &'static str, params: Value| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "INSERT INTO device_requests (kind, params) VALUES ($1, $2) RETURNING id",
            )
            .bind(kind)
            .bind(params)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let status = |id: i64| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, Option<Value>)>(
                "SELECT status, result FROM device_requests WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    // Simulator: verify writes every modbus tag's columns.
    let sim = Target {
        simulator: true,
        host: String::new(),
        port: 502,
        unit_id: 1,
        opts: opts(),
    };
    let mut poller =
        Poller::with_parts(Simulator::with_seed(chrono_tz::UTC, 5), Backoff::default());
    let v = enqueue("verify", json!({})).await;
    let r = enqueue("read", json!({"tag_id": "ac_power"})).await;
    assert!(requests::process_one(&pool, &mut poller, &sim).await);
    assert!(requests::process_one(&pool, &mut poller, &sim).await);
    assert!(!requests::process_one(&pool, &mut poller, &sim).await);
    let (st, res) = status(v).await;
    assert_eq!(st, "done");
    let res = res.unwrap();
    assert_eq!(res["simulated"], true);
    let (untested, ok): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE last_test_at IS NULL), count(*) FILTER (WHERE last_test_ok)
           FROM tags WHERE source = 'modbus'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(untested, 0);
    assert_eq!(ok as u64, res["total"].as_u64().unwrap());
    let (st, res) = status(r).await;
    assert_eq!(st, "done");
    assert_eq!(res.unwrap()["count"], 2);

    // A layout change clears the stored result (trigger).
    sqlx::query("UPDATE tags SET address = address + 1000 WHERE key = 'ac_power'")
        .execute(&pool)
        .await
        .unwrap();
    let cleared: Option<bool> =
        sqlx::query_scalar("SELECT last_test_ok FROM tags WHERE key = 'ac_power'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(cleared, None);

    // Real device path: tags outside the served map fail with illegal address.
    let mut regs = Registers::default();
    for a in 0..=124 {
        regs.input.insert(a, 1);
    }
    let (port, _state) = serve(regs).await;
    let real = Target {
        simulator: false,
        host: "127.0.0.1".into(),
        port,
        unit_id: 1,
        opts: opts(),
    };
    let v = enqueue("verify", json!({})).await;
    assert!(requests::process_one(&pool, &mut poller, &real).await);
    let (st, res) = status(v).await;
    assert_eq!(st, "done");
    let res = res.unwrap();
    assert_eq!(res["simulated"], false);
    assert!(res["failed"].as_u64().unwrap() > 0);
    let (ok, err): (Option<bool>, Option<String>) =
        sqlx::query_as("SELECT last_test_ok, last_test_error FROM tags WHERE key = 'load_power'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(ok, Some(false));
    assert!(err.unwrap().contains("Illegal data address"));
    let raw: Option<Vec<i32>> =
        sqlx::query_scalar("SELECT last_test_raw FROM tags WHERE key = 'pv_power'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(raw, Some(vec![1, 1]));

    // Stale pending requests expire instead of running late; running ones are recovered.
    let old = enqueue("read", json!({"fc": 4, "address": 0})).await;
    sqlx::query(
        "UPDATE device_requests SET created_at = now() - interval '10 minutes' WHERE id = $1",
    )
    .bind(old)
    .execute(&pool)
    .await
    .unwrap();
    assert!(!requests::process_one(&pool, &mut poller, &real).await);
    let (st, res) = status(old).await;
    assert_eq!(st, "error");
    assert!(res.unwrap()["error"]
        .as_str()
        .unwrap()
        .contains("not responding"));
    let stuck = enqueue("scan", json!({"fc": 4, "start": 0, "count": 10})).await;
    sqlx::query("UPDATE device_requests SET status = 'running' WHERE id = $1")
        .bind(stuck)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(requests::recover(&pool).await.unwrap(), 1);
    assert_eq!(status(stuck).await.0, "error");
}
