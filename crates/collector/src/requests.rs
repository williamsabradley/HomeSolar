//! Unit 12: on-demand device requests (verify all registers, discovery scan, single read).
//!
//! The inverter's Modbus TCP gateway accepts only one client, and the collector holds that
//! connection. So the server never talks to the device itself: it inserts a row into
//! `device_requests`, and the collector claims pending rows between polls
//! (`FOR UPDATE SKIP LOCKED`), runs them over its own connection (honouring the inter-request
//! delay), and writes the result back. In simulator mode requests are answered from the
//! simulator's values for catalog addresses (zeros elsewhere) with `simulated: true`.
//!
//! Request kinds and params:
//! * `verify` `{}`: read every modbus tag (enabled or not) on its own. Each tag's outcome is
//!   stored in `tags.last_test_*`; the result lists raw words, decoded value, errors and
//!   plausibility warnings per tag.
//! * `scan` `{fc, start, count<=125}`: one block read; returns the words and the non-zero
//!   addresses no catalog tag covers (to discover registers).
//! * `read` `{fc, address, count}` or `{tag_id}` (id or key): one read; used by
//!   `POST /api/modbus/test-read`.
use std::collections::HashSet;
use std::time::Instant;

use chrono::{DateTime, Utc};
use common::registers::{Tag, TAG_COLUMNS};
use serde_json::{json, Value};
use sqlx::PgPool;

use crate::fake::Registers;
use crate::modbus::{fc_of, Client, MAX_BLOCK};
use crate::poller::{Poller, Target};

/// Pending requests older than this are not executed any more (the server has given up on
/// them and reports "collector not responding").
pub const EXPIRE_SECS: i64 = 120;

/// A claimed request.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Request {
    pub id: i64,
    pub kind: String,
    pub params: Value,
}

/// Where reads go: the live Modbus connection, or a register image built from the simulator.
pub enum Device<'a> {
    Real(&'a mut Client),
    Sim(Registers),
}

impl Device<'_> {
    pub fn simulated(&self) -> bool {
        matches!(self, Device::Sim(_))
    }

    /// Outer `Err`: the connection is unusable (IO error, timeout). Inner `Err`: the device
    /// answered with a Modbus exception.
    pub async fn read(
        &mut self,
        fc: u8,
        start: u16,
        count: u16,
    ) -> anyhow::Result<Result<Vec<u16>, String>> {
        match self {
            Device::Real(c) => c.read_raw(fc, start, count).await,
            Device::Sim(regs) => {
                if count == 0 || count > MAX_BLOCK || start as u32 + count as u32 > 65536 {
                    return Ok(Err("modbus exception: Illegal data value".into()));
                }
                let map = if fc == 3 { &regs.holding } else { &regs.input };
                Ok(Ok((0..count)
                    .map(|i| map.get(&(start + i)).copied().unwrap_or(0))
                    .collect()))
            }
        }
    }
}

/// Build the simulated register image for `tags` at `now`.
pub fn sim_registers(poller: &mut Poller, now: DateTime<Utc>, tags: &[Tag]) -> Registers {
    let mut regs = Registers::default();
    for (id, v) in poller.simulate(now, tags) {
        if let Some(t) = tags.iter().find(|t| t.id == id) {
            regs.set_tag(t, v);
        }
    }
    regs
}

/// Outcome of executing one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// `Ok(result)` → status `done`; `Err(result)` → status `error` (`result.error` says why,
    /// and may carry partial results).
    pub result: Result<Value, Value>,
    /// Set when the connection broke during the request: the caller drops it and backs off.
    pub conn_lost: Option<String>,
    /// Per-tag verification outcomes to persist into `tags.last_test_*`.
    pub tests: Vec<TagTest>,
}

impl Outcome {
    fn err(msg: impl Into<String>) -> Self {
        Self {
            result: Err(json!({ "error": msg.into() })),
            conn_lost: None,
            tests: Vec::new(),
        }
    }
}

/// One tag's verification outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct TagTest {
    pub tag_id: i32,
    /// The register layout that was read (persisted only if the tag still has it).
    pub fc: i16,
    pub address: i32,
    pub dtype: String,
    pub scale: f64,
    pub ok: bool,
    pub raw: Vec<u16>,
    pub value: Option<f64>,
    pub error: Option<String>,
}

fn param_u64(p: &Value, k: &str) -> Result<Option<u64>, String> {
    match p.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{k} must be a non-negative integer")),
    }
}

/// Validate `{fc, start|address, count}`.
fn block_params(p: &Value, start_key: &str) -> Result<(u8, u16, u16), String> {
    let fc = match param_u64(p, "fc")?.unwrap_or(4) {
        3 => 3,
        4 => 4,
        _ => return Err("fc must be 3 (holding) or 4 (input)".into()),
    };
    let start = param_u64(p, start_key)?.ok_or_else(|| format!("{start_key} is required"))?;
    let count = param_u64(p, "count")?.unwrap_or(1);
    if !(1..=MAX_BLOCK as u64).contains(&count) {
        return Err(format!("count must be 1..{MAX_BLOCK}"));
    }
    if start + count > 65536 {
        return Err(format!("{start_key} + count must not exceed 65536"));
    }
    Ok((fc, start as u16, count as u16))
}

/// Execute `req` against `dev`. `tags` are all modbus tags (enabled or not).
pub async fn execute(dev: &mut Device<'_>, req: &Request, tags: &[Tag]) -> Outcome {
    match req.kind.as_str() {
        "verify" => verify(dev, tags).await,
        "scan" => scan(dev, &req.params, tags).await,
        "read" => read(dev, &req.params, tags).await,
        k => Outcome::err(format!("unknown request kind {k:?}")),
    }
}

fn conn_lost(e: &anyhow::Error) -> String {
    format!("connection lost: {e:#}")
}

async fn verify(dev: &mut Device<'_>, tags: &[Tag]) -> Outcome {
    let simulated = dev.simulated();
    let tested_at = Utc::now();
    let mut order: Vec<&Tag> = tags.iter().filter(|t| !t.is_virtual()).collect();
    order.sort_by_key(|t| (fc_of(t), t.address));
    let mut results = Vec::with_capacity(order.len());
    let mut tests = Vec::with_capacity(order.len());
    let mut lost: Option<String> = None;
    for t in &order {
        let dtype = t.dtype();
        let n = dtype.words();
        let base = json!({
            "tag_id": t.id, "key": t.key, "name": t.name, "grp": t.grp, "unit": t.unit,
            "enabled": t.enabled, "fc": fc_of(t), "address": t.address, "dtype": t.dtype,
            "scale": t.scale,
        });
        let mut test = TagTest {
            tag_id: t.id,
            fc: t.fc,
            address: t.address,
            dtype: t.dtype.clone(),
            scale: t.scale,
            ok: false,
            raw: Vec::new(),
            value: None,
            error: None,
        };
        if t.address < 0 || t.address as u32 + n as u32 > 65536 {
            test.error = Some("address out of range".into());
        } else {
            match dev.read(fc_of(t), t.address as u16, n).await {
                Ok(Ok(words)) => {
                    test.ok = true;
                    test.value = dtype.decode(&words).map(|r| r * t.scale);
                    test.raw = words;
                }
                Ok(Err(e)) => test.error = Some(e),
                Err(e) => {
                    lost = Some(conn_lost(&e));
                    break;
                }
            }
        }
        let warnings = if test.ok {
            common::verify::warnings(t, &test.raw, test.value)
        } else {
            Vec::new()
        };
        let mut r = base;
        let o = r.as_object_mut().expect("object");
        o.insert("ok".into(), json!(test.ok));
        o.insert("raw".into(), json!(test.raw));
        o.insert("value".into(), json!(test.value));
        o.insert("error".into(), json!(test.error));
        o.insert("warnings".into(), json!(warnings));
        results.push(r);
        tests.push(test);
    }
    let ok = results.iter().filter(|r| r["ok"] == true).count();
    let warned = results
        .iter()
        .filter(|r| r["warnings"].as_array().is_some_and(|w| !w.is_empty()))
        .count();
    let mut body = json!({
        "simulated": simulated,
        "tested_at": tested_at,
        "total": order.len(),
        "tested": results.len(),
        "ok": ok,
        "failed": results.len() - ok,
        "warnings": warned,
        "results": results,
    });
    let result = match &lost {
        None => Ok(body),
        Some(e) => {
            body["error"] = json!(format!(
                "{e} (after {} of {} tags)",
                tests.len(),
                order.len()
            ));
            Err(body)
        }
    };
    Outcome {
        result,
        conn_lost: lost,
        tests,
    }
}

async fn scan(dev: &mut Device<'_>, p: &Value, tags: &[Tag]) -> Outcome {
    let (fc, start, count) = match block_params(p, "start") {
        Ok(x) => x,
        Err(e) => return Outcome::err(e),
    };
    let started = Instant::now();
    let words = match dev.read(fc, start, count).await {
        Ok(Ok(w)) => w,
        Ok(Err(e)) => return Outcome::err(format!("{e} for fc{fc} {start}+{count}")),
        Err(e) => {
            let msg = conn_lost(&e);
            let mut o = Outcome::err(msg.clone());
            o.conn_lost = Some(msg);
            return o;
        }
    };
    let covered: HashSet<u32> = tags
        .iter()
        .filter(|t| !t.is_virtual() && fc_of(t) == fc && t.address >= 0)
        .flat_map(|t| {
            let a = t.address as u32;
            a..a + t.dtype().words() as u32
        })
        .collect();
    let uncatalogued: Vec<Value> = words
        .iter()
        .enumerate()
        .filter(|&(i, &w)| w != 0 && !covered.contains(&(start as u32 + i as u32)))
        .map(|(i, &w)| json!({ "address": start as u32 + i as u32, "value": w }))
        .collect();
    Outcome {
        result: Ok(json!({
            "simulated": dev.simulated(),
            "fc": fc,
            "start": start,
            "count": count,
            "words": words,
            "uncatalogued": uncatalogued,
            "ms": started.elapsed().as_millis() as u64,
        })),
        conn_lost: None,
        tests: Vec::new(),
    }
}

async fn read(dev: &mut Device<'_>, p: &Value, tags: &[Tag]) -> Outcome {
    let plan = match p.get("tag_id").filter(|v| !v.is_null()) {
        Some(id) => {
            let id = match id {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => return Outcome::err("tag_id must be a number or key"),
            };
            match tags
                .iter()
                .find(|t| !t.is_virtual() && (t.key == id || t.id.to_string() == id))
            {
                Some(t)
                    if t.address >= 0 && t.address as u32 + t.dtype().words() as u32 <= 65536 =>
                {
                    Ok((fc_of(t), t.address as u16, t.dtype().words()))
                }
                Some(_) => Err("tag address out of range".to_string()),
                None => Err(format!("unknown modbus tag {id:?}")),
            }
        }
        None => block_params(p, "address"),
    };
    let (fc, address, count) = match plan {
        Ok(x) => x,
        Err(e) => return Outcome::err(e),
    };
    let started = Instant::now();
    match dev.read(fc, address, count).await {
        Ok(Ok(words)) => Outcome {
            result: Ok(json!({
                "simulated": dev.simulated(),
                "fc": fc,
                "address": address,
                "count": count,
                "words": words,
                "ms": started.elapsed().as_millis() as u64,
            })),
            conn_lost: None,
            tests: Vec::new(),
        },
        Ok(Err(e)) => Outcome::err(format!(
            "inverter returned {e} for fc{fc} {address}+{count}"
        )),
        Err(e) => {
            let msg = conn_lost(&e);
            let mut o = Outcome::err(msg.clone());
            o.conn_lost = Some(msg);
            o
        }
    }
}

/// At startup: requests a previous collector process left `running` can never finish.
pub async fn recover(pool: &PgPool) -> anyhow::Result<u64> {
    Ok(sqlx::query(
        "UPDATE device_requests SET status = 'error', finished_at = now(),
                result = jsonb_build_object('error', 'collector restarted while running this request')
          WHERE status = 'running'",
    )
    .execute(pool)
    .await?
    .rows_affected())
}

/// Expire stale pending requests, then claim the oldest pending one (if any).
pub async fn claim(pool: &PgPool) -> anyhow::Result<Option<Request>> {
    sqlx::query(
        "UPDATE device_requests SET status = 'error', finished_at = now(),
                result = jsonb_build_object('error', 'collector not responding (request expired before it ran)')
          WHERE status = 'pending' AND created_at < now() - make_interval(secs => $1)",
    )
    .bind(EXPIRE_SECS as f64)
    .execute(pool)
    .await?;
    Ok(sqlx::query_as(
        "UPDATE device_requests SET status = 'running', started_at = now()
          WHERE id = (SELECT id FROM device_requests WHERE status = 'pending'
                       ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED)
         RETURNING id, kind, params",
    )
    .fetch_optional(pool)
    .await?)
}

/// Store the outcome: request status/result and the per-tag test columns. A tag's result is
/// only written if its register layout is unchanged since the read.
pub async fn finish(pool: &PgPool, id: i64, out: &Outcome) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    if !out.tests.is_empty() {
        let at = Utc::now();
        for t in &out.tests {
            let raw: Vec<i32> = t.raw.iter().map(|&w| w as i32).collect();
            sqlx::query(
                "UPDATE tags SET last_test_at = $2, last_test_ok = $3, last_test_raw = $4,
                        last_test_value = $5, last_test_error = $6
                  WHERE id = $1 AND fc = $7 AND address = $8 AND dtype = $9 AND scale = $10",
            )
            .bind(t.tag_id)
            .bind(at)
            .bind(t.ok)
            .bind(&raw)
            .bind(t.value.filter(|v| v.is_finite()))
            .bind(&t.error)
            .bind(t.fc)
            .bind(t.address)
            .bind(&t.dtype)
            .bind(t.scale)
            .execute(&mut *tx)
            .await?;
        }
    }
    let (status, result) = match &out.result {
        Ok(v) => ("done", v),
        Err(v) => ("error", v),
    };
    sqlx::query(
        "UPDATE device_requests SET status = $2, result = $3, finished_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(result)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// All modbus tags (enabled or not).
pub async fn modbus_tags(pool: &PgPool) -> anyhow::Result<Vec<Tag>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {TAG_COLUMNS} FROM tags WHERE source = 'modbus' ORDER BY fc, address"
    ))
    .fetch_all(pool)
    .await?)
}

/// Claim and run one pending request over the poller's connection (or the simulator).
/// Returns true if a request was handled, so the caller can look for another.
pub async fn process_one(pool: &PgPool, poller: &mut Poller, target: &Target) -> bool {
    let req = match claim(pool).await {
        Ok(Some(r)) => r,
        Ok(None) => return false,
        Err(e) => {
            tracing::debug!("claiming device requests failed: {e:#}");
            return false;
        }
    };
    tracing::info!(id = req.id, kind = %req.kind, params = %req.params, "device request");
    let out = match modbus_tags(pool).await {
        Err(e) => Outcome::err(format!("loading tags failed: {e}")),
        Ok(tags) => run(poller, target, &req, &tags).await,
    };
    if let Some(e) = &out.conn_lost {
        poller.request_failed(e);
    }
    if let Err(e) = finish(pool, req.id, &out).await {
        tracing::error!(id = req.id, "storing device request result failed: {e:#}");
        // Do not leave it `running` forever.
        let _ = sqlx::query(
            "UPDATE device_requests SET status = 'error', finished_at = now(),
                    result = jsonb_build_object('error', $2::text) WHERE id = $1",
        )
        .bind(req.id)
        .bind(format!("storing the result failed: {e}"))
        .execute(pool)
        .await;
    }
    true
}

/// Execute `req` against the simulator or the poller's live connection.
pub async fn run(poller: &mut Poller, target: &Target, req: &Request, tags: &[Tag]) -> Outcome {
    if target.simulator {
        let mut dev = Device::Sim(sim_registers(poller, Utc::now(), tags));
        return execute(&mut dev, req, tags).await;
    }
    match poller.request_client(target).await {
        Ok(client) => execute(&mut Device::Real(client), req, tags).await,
        Err(e) => Outcome::err(format!("collector is not connected to the inverter: {e}")),
    }
}
