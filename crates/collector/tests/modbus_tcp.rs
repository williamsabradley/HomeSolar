//! Integration tests: a real tokio-modbus TCP server on a random localhost port, read through
//! `modbus::Client` and `poller::Poller`.
use std::collections::HashMap;
use std::time::Duration;

use chrono::Utc;
use collector::fake::{self, Registers, State};
use collector::modbus::{Backoff, Client, Options};
use collector::poller::{Poller, Target};
use collector::simulator::Simulator;
use common::registers::Tag;
use tokio::net::TcpListener;

fn tag(id: i32, fc: i16, address: i32, dtype: &str, scale: f64, kind: &str) -> Tag {
    Tag {
        id,
        key: format!("t{id}"),
        name: String::new(),
        grp: String::new(),
        address,
        fc,
        dtype: dtype.into(),
        scale,
        unit: String::new(),
        kind: kind.into(),
        enabled: true,
        verified: true,
        description: String::new(),
        source: "modbus".into(),
        expression: None,
    }
}

fn opts() -> Options {
    Options {
        timeout: Duration::from_millis(500),
        request_delay: Duration::from_millis(5),
    }
}

/// Input registers 0..=9 and 100..=103, holding 0..=1. Addresses 500+ are illegal.
fn registers() -> Registers {
    let mut r = Registers::default();
    let words: [(u16, u16); 14] = [
        (0, 1),      // status u16
        (1, 0x0001), // pv_power u32 hi
        (2, 0x86A0), // lo -> 100000 raw * 0.1 = 10000.0
        (3, 3605),   // pv1 voltage u16 * 0.1 = 360.5
        (4, 0xFFFF), // sentinel u16
        (5, 0xFFFE), // i32 hi
        (6, 0x7960), // i32 lo -> -100000
        (7, 0xFF38), // i16 -200 * 0.1 = -20.0
        (8, 0x0000), // u32 counter hi
        (9, 0x3039), // lo -> 12345 * 0.1 = 1234.5
        (100, 42),
        (101, 43),
        (102, 0xFFFF), // u32 sentinel
        (103, 0xFFFF),
    ];
    r.input.extend(words);
    r.holding.extend([(0, 600), (1, 7)]);
    r
}

fn tags() -> Vec<Tag> {
    vec![
        tag(1, 4, 0, "u16", 1.0, "state"),
        tag(2, 4, 1, "u32", 0.1, "gauge"),
        tag(3, 4, 3, "u16", 0.1, "gauge"),
        tag(4, 4, 4, "u16", 0.1, "gauge"),
        tag(5, 4, 5, "i32", 1.0, "gauge"),
        tag(6, 4, 7, "i16", 0.1, "gauge"),
        tag(7, 4, 8, "u32", 0.1, "counter"),
        tag(8, 4, 100, "u16", 1.0, "gauge"),
        tag(9, 4, 101, "u16", 1.0, "gauge"),
        tag(10, 4, 102, "u32", 1.0, "gauge"),
        tag(11, 3, 0, "u16", 1.0, "gauge"),
        tag(12, 3, 1, "u16", 1.0, "gauge"),
        // Block at 500: not served -> illegal data address, skipped.
        tag(13, 4, 500, "u16", 1.0, "gauge"),
        tag(14, 4, 501, "u32", 1.0, "gauge"),
    ]
}

async fn start(state: State) -> (u16, tokio::task::JoinHandle<std::io::Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (port, fake::spawn(listener, state))
}

/// Bind `port` again after the old listener was aborted (its drop is asynchronous).
async fn rebind(port: u16) -> TcpListener {
    for _ in 0..50 {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", port)).await {
            return l;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("could not rebind port {port}");
}

fn approx(m: &HashMap<i32, f64>, id: i32, want: f64) {
    let got = *m
        .get(&id)
        .unwrap_or_else(|| panic!("tag {id} missing: {m:?}"));
    assert!(
        (got - want).abs() < 1e-9,
        "tag {id}: got {got}, want {want}"
    );
}

#[tokio::test]
async fn reads_and_decodes_with_illegal_block_skipped() {
    let state = State::new(registers());
    let (port, server) = start(state).await;
    let mut c = Client::connect("127.0.0.1", port, 1, opts()).await.unwrap();
    let tags = tags();
    let out = c.read_tags(&tags).await.unwrap();
    let m: HashMap<i32, f64> = out.values.iter().copied().collect();

    approx(&m, 1, 1.0);
    approx(&m, 2, 10000.0);
    approx(&m, 3, 360.5);
    approx(&m, 5, -100000.0);
    approx(&m, 6, -20.0);
    approx(&m, 7, 1234.5);
    approx(&m, 8, 42.0);
    approx(&m, 9, 43.0);
    approx(&m, 11, 600.0);
    approx(&m, 12, 7.0);
    // Sentinels dropped.
    assert!(!m.contains_key(&4));
    assert!(!m.contains_key(&10));
    assert_eq!(out.invalid, 2);
    // Illegal address block reported, its tags absent, connection kept.
    assert!(!m.contains_key(&13) && !m.contains_key(&14));
    // The failed block fc4 500+3 is retried tag by tag; both tags are rejected.
    let blocks: Vec<&str> = out.errors.iter().map(|e| e.block.as_str()).collect();
    assert_eq!(blocks, vec!["fc4 500+1 (t13)", "fc4 501+2 (t14)"]);
    for e in &out.errors {
        assert!(
            e.error.to_lowercase().contains("illegal data address"),
            "{}",
            e.error
        );
    }
    // The same connection still works; rejected tags are remembered (still reported).
    let again = c.read_tags(&tags).await.unwrap();
    assert_eq!(again.values, out.values);
    assert_eq!(again.errors, out.errors);
    assert_eq!(c.read_raw(4, 0, 3).await.unwrap(), Ok(vec![1, 1, 0x86A0]));
    server.abort();
}

#[tokio::test]
async fn poller_reconnects_with_backoff_and_reports_failures() {
    let state = State::new(registers());
    let (port, server) = start(state.clone()).await;
    let target = Target {
        simulator: false,
        host: "127.0.0.1".into(),
        port,
        unit_id: 1,
        opts: opts(),
    };
    let backoff = Backoff::new(Duration::from_millis(200), Duration::from_millis(800));
    let mut p = Poller::with_parts(Simulator::with_seed(chrono_tz::UTC, 1), backoff);
    let tags = tags();

    let poll = p.poll(&target, Utc::now(), &tags).await;
    assert!(poll.error.is_none(), "{:?}", poll.error);
    assert_eq!(poll.values.len(), 10);
    assert_eq!(poll.errors.len(), 2);
    assert!(p.connected());
    assert_eq!(p.consecutive_failures, 0);

    // Dongle hangs and the listener goes away: the read times out, connection dropped,
    // nothing is returned (no zeros).
    server.abort();
    state.set_mute(true);
    let poll = p.poll(&target, Utc::now(), &tags).await;
    assert!(poll.values.is_empty());
    assert!(
        poll.error.as_deref().unwrap().contains("timeout"),
        "{:?}",
        poll.error
    );
    assert!(!p.connected());
    assert_eq!(p.consecutive_failures, 1);

    // While backing off no connection is attempted.
    let poll = p.poll(&target, Utc::now(), &tags).await;
    assert!(
        poll.error.as_deref().unwrap().contains("retrying"),
        "{:?}",
        poll.error
    );
    assert_eq!(p.consecutive_failures, 2);

    // After the backoff (200 ms) the connect is refused.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let poll = p.poll(&target, Utc::now(), &tags).await;
    assert!(
        poll.error.as_deref().unwrap().contains("connect"),
        "{:?}",
        poll.error
    );
    assert_eq!(p.consecutive_failures, 3);

    // Server comes back on the same port: reconnect after the (doubled) backoff.
    state.set_mute(false);
    let listener = rebind(port).await;
    let server = fake::spawn(listener, state.clone());
    tokio::time::sleep(Duration::from_millis(800)).await; // backoff is now 400 ms
    let poll = p.poll(&target, Utc::now(), &tags).await;
    assert!(poll.error.is_none(), "{:?}", poll.error);
    assert_eq!(poll.values.len(), 10);
    assert!(p.connected());
    assert_eq!(p.reconnects, 1);
    assert_eq!(p.consecutive_failures, 0);

    // A counter that goes backwards is skipped, other tags still flow.
    state.regs.lock().unwrap().input.insert(9, 0x3000);
    let poll = p.poll(&target, Utc::now(), &tags).await;
    assert!(poll.error.is_none());
    assert!(!poll.values.iter().any(|(id, _)| *id == 7));
    assert_eq!(poll.values.len(), 9);
    server.abort();
}

#[tokio::test]
async fn all_blocks_illegal_is_a_failed_poll() {
    let (port, server) = start(State::new(Registers::default())).await;
    let target = Target {
        simulator: false,
        host: "127.0.0.1".into(),
        port,
        unit_id: 1,
        opts: opts(),
    };
    let mut p = Poller::with_parts(Simulator::with_seed(chrono_tz::UTC, 1), Backoff::default());
    let poll = p.poll(&target, Utc::now(), &tags()).await;
    assert!(poll.values.is_empty());
    assert!(
        poll.error
            .as_deref()
            .unwrap()
            .starts_with("no data: 14 reads failed"),
        "{:?}",
        poll.error
    );
    assert!(p.connected(), "exceptions must not drop the connection");
    assert_eq!(p.consecutive_failures, 1);
    server.abort();
}

#[tokio::test]
async fn unsupported_gap_falls_back_to_single_reads() {
    // Only 200 and 205 exist; the planner merges them into fc4 200+6 which the device
    // rejects because 201..=204 are unsupported.
    let mut r = Registers::default();
    r.input.extend([(200, 11), (205, 22)]);
    let (port, server) = start(State::new(r)).await;
    let tags = vec![
        tag(1, 4, 200, "u16", 1.0, "gauge"),
        tag(2, 4, 205, "u16", 1.0, "gauge"),
    ];
    assert_eq!(collector::modbus::plan_blocks(&tags).len(), 1);
    let mut c = Client::connect("127.0.0.1", port, 1, opts()).await.unwrap();
    for _ in 0..3 {
        let out = c.read_tags(&tags).await.unwrap();
        assert_eq!(out.values, vec![(1, 11.0), (2, 22.0)]);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
    }
    server.abort();
}
