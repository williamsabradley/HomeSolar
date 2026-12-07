//! One poll cycle: picks the data source (simulator or inverter), manages the single Modbus
//! connection with exponential reconnect backoff, applies the sanity filter and tracks the
//! counters reported in `collector_status`.
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use common::registers::Tag;

use crate::modbus::{self, Backoff, BlockError, Client};
use crate::sanity;
use crate::simulator::Simulator;

/// Where to read from. A change of any field drops the connection and resets state.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub simulator: bool,
    pub host: String,
    pub port: u16,
    pub unit_id: u8,
    pub opts: modbus::Options,
}

/// Outcome of a single poll.
#[derive(Debug, Default)]
pub struct Poll {
    /// Valid (tag_id, value) pairs to store. Empty when the poll failed entirely.
    pub values: Vec<(i32, f64)>,
    /// Blocks skipped this poll (Modbus exceptions).
    pub errors: Vec<BlockError>,
    /// Set when no data could be read at all.
    pub error: Option<String>,
    /// Samples dropped by the sanity filter (sentinels, backwards counters).
    pub discarded: usize,
}

pub struct Poller {
    sim: Simulator,
    client: Option<Client>,
    target: Option<Target>,
    backoff: Backoff,
    retry_at: Option<Instant>,
    /// Why the connection is down (shown while backing off).
    down_reason: Option<String>,
    filter: sanity::Filter,
    ever_connected: bool,
    /// Counter baselines from [`Poller::restore`], re-applied when the target changes.
    restored: Vec<(i32, f64)>,
    /// Successful re-connections after the connection was lost.
    pub reconnects: u64,
    /// Polls in a row that produced no data.
    pub consecutive_failures: u64,
}

impl Poller {
    pub fn new(tz: Tz) -> Self {
        Self::with_parts(Simulator::new(tz), Backoff::default())
    }

    pub fn with_parts(sim: Simulator, backoff: Backoff) -> Self {
        Self {
            sim,
            client: None,
            target: None,
            backoff,
            retry_at: None,
            down_reason: None,
            filter: sanity::Filter::new(),
            ever_connected: false,
            restored: Vec::new(),
            reconnects: 0,
            consecutive_failures: 0,
        }
    }

    /// Restore state from the last stored values `(tag_id, key, kind, ts, value)`: seeds the
    /// counter filter's baselines and the simulator's energy counters.
    pub fn restore(&mut self, latest: &[(i32, String, String, DateTime<Utc>, f64)]) {
        for (id, _, kind, _, v) in latest {
            if kind == "counter" {
                self.filter.seed(*id, *v);
            }
        }
        let rows: Vec<(&str, DateTime<Utc>, f64)> = latest
            .iter()
            .map(|(_, k, _, ts, v)| (k.as_str(), *ts, *v))
            .collect();
        self.sim.restore(&rows);
        self.restored = latest
            .iter()
            .filter(|r| r.2 == "counter")
            .map(|r| (r.0, r.4))
            .collect();
    }

    /// True while a Modbus connection is open (or the simulator is in use).
    pub fn connected(&self) -> bool {
        match &self.target {
            Some(t) if t.simulator => true,
            Some(_) => self.client.is_some(),
            None => false,
        }
    }

    fn drop_client(&mut self) {
        if self.client.take().is_some() {
            tracing::info!("modbus connection dropped");
        }
    }

    /// Switch to `target`, resetting the connection and filter state if it changed.
    fn retarget(&mut self, target: &Target) {
        if self.target.as_ref() != Some(target) {
            if self.target.is_some() {
                tracing::info!(?target, "collector target changed");
            }
            self.drop_client();
            self.backoff.reset();
            self.retry_at = None;
            self.filter.reset();
            for &(id, v) in &self.restored {
                self.filter.seed(id, v);
            }
            self.ever_connected = false;
            self.target = Some(target.clone());
        }
    }

    /// The open Modbus connection to `target` (a real inverter, not the simulator), connecting
    /// first if needed. While backing off after a failure this returns the reason instead.
    async fn connect(&mut self, target: &Target) -> Result<&mut Client, String> {
        if target.host.is_empty() {
            return Err("no inverter host configured".into());
        }
        if self.client.is_none() {
            if let Some(at) = self.retry_at {
                let now = Instant::now();
                if now < at {
                    let left = at - now;
                    return Err(format!(
                        "not connected ({}); retrying in {:.0}s",
                        self.down_reason.as_deref().unwrap_or("backing off"),
                        left.as_secs_f64().ceil()
                    ));
                }
            }
            match Client::connect(&target.host, target.port, target.unit_id, target.opts).await {
                Ok(c) => {
                    if self.ever_connected {
                        self.reconnects += 1;
                    }
                    self.ever_connected = true;
                    self.retry_at = None;
                    self.client = Some(c);
                }
                Err(e) => {
                    let d = self.schedule_retry();
                    tracing::warn!("modbus connect failed (retry in {d:?}): {e:#}");
                    self.down_reason = Some(format!("connect failed: {e:#}"));
                    return Err(format!("connect failed: {e:#}"));
                }
            }
        }
        Ok(self.client.as_mut().expect("connected above"))
    }

    /// On-demand access for device requests (unit 12, `requests.rs`): the connection the poll
    /// loop uses, so the single-client gateway never sees a second client.
    pub async fn request_client(&mut self, target: &Target) -> Result<&mut Client, String> {
        self.retarget(target);
        self.connect(target).await
    }

    /// Report that a device request lost the connection (IO error or timeout): drop it and
    /// back off like a failed poll would.
    pub fn request_failed(&mut self, error: &str) {
        self.drop_client();
        let d = self.schedule_retry();
        tracing::warn!("modbus request failed, reconnecting in {d:?}: {error}");
        self.down_reason = Some(error.to_string());
    }

    /// Drop the connection without backing off, so the next request reconnects at once (a
    /// device request saw one register time out; the link itself may be fine).
    pub fn reset_connection(&mut self) {
        self.drop_client();
    }

    /// Simulated values for `tags` at `now` (simulator mode device requests). Steps a copy,
    /// so requests do not disturb the simulation the polls see.
    pub fn simulate(&self, now: DateTime<Utc>, tags: &[Tag]) -> Vec<(i32, f64)> {
        self.sim.clone().step(now, tags)
    }

    fn schedule_retry(&mut self) -> Duration {
        let d = self.backoff.fail();
        self.retry_at = Some(Instant::now() + d);
        d
    }

    /// Run one poll of `tags` (non-virtual, enabled) against `target`.
    pub async fn poll(&mut self, target: &Target, now: DateTime<Utc>, tags: &[Tag]) -> Poll {
        self.retarget(target);
        let mut poll = self.read(target, now, tags).await;
        let before = poll.values.len();
        self.filter.apply(tags, &mut poll.values);
        poll.discarded += before - poll.values.len();
        if poll.values.is_empty() && poll.error.is_none() && !tags.is_empty() {
            poll.error = Some(if poll.errors.is_empty() {
                "no valid values".to_string()
            } else {
                format!(
                    "no data: {} reads failed: {}",
                    poll.errors.len(),
                    poll.errors[0].error
                )
            });
        }
        if poll.error.is_some() {
            poll.values.clear();
            self.consecutive_failures += 1;
        } else {
            self.consecutive_failures = 0;
        }
        poll
    }

    async fn read(&mut self, target: &Target, now: DateTime<Utc>, tags: &[Tag]) -> Poll {
        if target.simulator {
            return Poll {
                values: self.sim.step(now, tags),
                ..Poll::default()
            };
        }
        let client = match self.connect(target).await {
            Ok(c) => c,
            Err(error) => {
                return Poll {
                    error: Some(error),
                    ..Poll::default()
                }
            }
        };
        match client.read_tags(tags).await {
            Ok(o) => {
                // Only a successful read proves the link healthy; a dongle that accepts TCP but
                // never answers keeps backing off.
                self.backoff.reset();
                for e in &o.errors {
                    tracing::debug!("block {} failed: {}", e.block, e.error);
                }
                Poll {
                    values: o.values,
                    errors: o.errors,
                    error: None,
                    discarded: o.invalid,
                }
            }
            Err(e) => {
                self.drop_client();
                let d = self.schedule_retry();
                tracing::warn!("modbus read failed, reconnecting in {d:?}: {e:#}");
                self.down_reason = Some(format!("{e:#}"));
                Poll {
                    error: Some(format!("{e:#}")),
                    ..Poll::default()
                }
            }
        }
    }
}
