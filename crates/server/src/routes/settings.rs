//! Unit 2 (settings): Modbus connection settings, collector status, and one-off test reads.
//! Test reads go through the running collector (unit 12, `registers.rs`); a direct connection
//! is used only when no collector is running.
use std::time::Duration;

use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use common::settings::{self, ModbusSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_modbus::client::{tcp, Reader};
use tokio_modbus::Slave;

use super::tags::parse_body;
use crate::{AppError, AppResult, AppState};

const TEST_READ_TIMEOUT: Duration = Duration::from_secs(5);

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

async fn get_modbus(State(st): State<AppState>) -> AppResult<Json<Option<ModbusSettings>>> {
    Ok(Json(settings::get(&st.pool, settings::MODBUS).await?))
}

/// Hostname (RFC 1123 labels) or IPv4/IPv6 literal. Empty is allowed only in simulator mode.
pub fn valid_host(host: &str) -> bool {
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    // Dotted all-numeric strings that failed IP parsing (e.g. 192.168.1.300) are typos, not names.
    if host
        .split('.')
        .all(|l| l.chars().all(|c| c.is_ascii_digit()))
    {
        return false;
    }
    !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

pub fn validate_modbus(s: &mut ModbusSettings) -> AppResult<()> {
    s.host = s.host.trim().to_string();
    if s.host.is_empty() {
        if !s.simulator {
            return Err(bad("host is required when the simulator is off"));
        }
    } else if !valid_host(&s.host) {
        return Err(bad(format!(
            "host {:?} is not a valid hostname or IP",
            s.host
        )));
    }
    if s.port == 0 {
        return Err(bad("port must be 1..65535"));
    }
    if !(1..=247).contains(&s.unit_id) {
        return Err(bad("unit_id must be 1..247"));
    }
    if !(1.0..=3600.0).contains(&s.poll_interval_s) {
        return Err(bad("poll_interval_s must be 1..3600"));
    }
    Ok(())
}

async fn put_modbus(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<ModbusSettings>> {
    let mut body: ModbusSettings = parse_body(body)?;
    validate_modbus(&mut body)?;
    settings::set(&st.pool, settings::MODBUS, &body).await?;
    Ok(Json(body))
}

async fn collector_status(
    State(st): State<AppState>,
) -> AppResult<Json<Option<serde_json::Value>>> {
    Ok(Json(
        settings::get(&st.pool, settings::COLLECTOR_STATUS).await?,
    ))
}

/// `{tag_id}` (id or key) or `{address, count?, fc?, dtype?, scale?}`.
#[derive(Debug, Deserialize)]
pub struct TestRead {
    pub tag_id: Option<Value>,
    pub address: Option<i64>,
    pub count: Option<i64>,
    pub fc: Option<i64>,
    pub dtype: Option<String>,
    pub scale: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct TestReadResult {
    pub fc: u8,
    pub address: u16,
    pub count: u16,
    pub words: Vec<u16>,
    /// Decoded, unscaled value (when a dtype is known).
    pub raw: Option<f64>,
    /// Decoded and scaled value.
    pub value: Option<f64>,
    pub ms: u64,
    /// `collector` (queued to the running collector, unit 12) or `direct` (own connection,
    /// used only when no collector is running).
    pub via: &'static str,
    /// True when the collector answered from its simulator.
    pub simulated: bool,
}

struct Plan {
    fc: u8,
    address: u16,
    count: u16,
    dtype: Option<common::registers::DType>,
    scale: f64,
}

async fn plan(st: &AppState, r: TestRead) -> AppResult<Plan> {
    use common::registers::DType;
    if let Some(id) = r.tag_id {
        let id = match &id {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.clone(),
            _ => return Err(bad("tag_id must be a number or key")),
        };
        let tag = super::tags::fetch(&st.pool, &id).await?.tag;
        if tag.is_virtual() {
            return Err(bad("virtual tags have no register to read"));
        }
        let dtype = tag.dtype();
        if tag.address < 0 || tag.address as i64 + dtype.words() as i64 > 65536 {
            return Err(bad(format!(
                "tag {} has an out-of-range address {}",
                tag.key, tag.address
            )));
        }
        return Ok(Plan {
            // Same rule as the collector: anything but 3 (holding) is read as input.
            fc: if tag.fc == 3 { 3 } else { 4 },
            address: tag.address as u16,
            count: dtype.words(),
            dtype: Some(dtype),
            scale: tag.scale,
        });
    }
    let address = r.address.ok_or_else(|| bad("give tag_id or address"))?;
    let dtype = match r.dtype.as_deref() {
        None | Some("") => None,
        Some(d) => {
            Some(DType::parse(d).ok_or_else(|| bad("dtype must be one of u16, i16, u32, i32"))?)
        }
    };
    let count = r
        .count
        .unwrap_or_else(|| dtype.map_or(1, |d| d.words() as i64));
    if !(1..=125).contains(&count) {
        return Err(bad("count must be 1..125"));
    }
    if address < 0 || address + count > 65536 {
        return Err(bad("address must be 0..65535"));
    }
    let fc = match r.fc.unwrap_or(4) {
        3 => 3,
        4 => 4,
        _ => return Err(bad("fc must be 3 (holding) or 4 (input)")),
    };
    let scale = r.scale.unwrap_or(1.0);
    if !scale.is_finite() {
        return Err(bad("scale must be finite"));
    }
    Ok(Plan {
        fc,
        address: address as u16,
        count: count as u16,
        dtype,
        scale,
    })
}

async fn test_read(
    State(st): State<AppState>,
    Json(body): Json<Value>,
) -> AppResult<Json<TestReadResult>> {
    let req: TestRead = parse_body(body)?;
    let p = plan(&st, req).await?;
    // The inverter's gateway accepts one client and the collector holds it: when the
    // collector is running, it performs the read over its own connection (unit 12).
    if super::registers::collector_alive(&st.pool).await? {
        return read_via_collector(&st, &p).await.map(Json);
    }
    let ms: ModbusSettings = settings::get(&st.pool, settings::MODBUS)
        .await?
        .ok_or_else(|| bad("Modbus settings have not been saved yet"))?;
    if ms.host.trim().is_empty() {
        return Err(bad(
            "no inverter host is configured (simulator mode); set the inverter host to test reads",
        ));
    }
    let started = std::time::Instant::now();
    let words = tokio::time::timeout(TEST_READ_TIMEOUT, read_words(&ms, &p))
        .await
        .map_err(|_| {
            bad(format!(
                "timed out after {}s talking to {}:{}",
                TEST_READ_TIMEOUT.as_secs(),
                ms.host,
                ms.port
            ))
        })??;
    let raw = p.dtype.and_then(|d| d.decode(&words));
    Ok(Json(TestReadResult {
        fc: p.fc,
        address: p.address,
        count: p.count,
        raw,
        value: raw.map(|r| r * p.scale),
        words,
        ms: started.elapsed().as_millis() as u64,
        via: "direct",
        simulated: false,
    }))
}

/// How long `POST /modbus/test-read` waits for the collector to answer.
const COLLECTOR_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Queue a `read` request for the collector and wait for its answer.
async fn read_via_collector(st: &AppState, p: &Plan) -> AppResult<TestReadResult> {
    use super::registers;
    let params = serde_json::json!({ "fc": p.fc, "address": p.address, "count": p.count });
    let id = registers::enqueue(&st.pool, "read", &params).await?;
    let r = registers::wait(&st.pool, id, COLLECTOR_READ_TIMEOUT).await?;
    let result = r.result.unwrap_or(Value::Null);
    match r.status.as_str() {
        "done" => {
            let words: Vec<u16> = result
                .get("words")
                .and_then(|w| serde_json::from_value(w.clone()).ok())
                .ok_or_else(|| {
                    AppError::Other(anyhow::anyhow!("collector result without words"))
                })?;
            let raw = p.dtype.and_then(|d| d.decode(&words));
            Ok(TestReadResult {
                fc: p.fc,
                address: p.address,
                count: p.count,
                raw,
                value: raw.map(|r| r * p.scale),
                words,
                ms: result.get("ms").and_then(Value::as_u64).unwrap_or(0),
                via: "collector",
                simulated: result.get("simulated") == Some(&Value::Bool(true)),
            })
        }
        "error" => {
            let msg = result
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            if msg.starts_with("cancelled") {
                Err(bad(format!(
                    "the collector did not pick up the read within {}s (busy or stalled)",
                    COLLECTOR_READ_TIMEOUT.as_secs()
                )))
            } else {
                Err(bad(msg.to_string()))
            }
        }
        _ => Err(bad(format!(
            "the collector did not finish the read within {}s (request {id} is still running)",
            COLLECTOR_READ_TIMEOUT.as_secs()
        ))),
    }
}

/// Short-lived connection: connect, read one block, drop. Note: single-client gateways (some
/// ShineLAN/WiFi dataloggers) may refuse this or briefly drop the collector's session.
async fn read_words(ms: &ModbusSettings, p: &Plan) -> AppResult<Vec<u16>> {
    let target = format!("{}:{}", ms.host, ms.port);
    let addr = tokio::net::lookup_host((ms.host.as_str(), ms.port))
        .await
        .map_err(|e| bad(format!("cannot resolve {target}: {e}")))?
        .next()
        .ok_or_else(|| bad(format!("no address found for {target}")))?;
    let mut ctx = tcp::connect_slave(addr, Slave(ms.unit_id))
        .await
        .map_err(|e| bad(format!("cannot connect to {target}: {e}")))?;
    let res = match p.fc {
        3 => ctx.read_holding_registers(p.address, p.count).await,
        _ => ctx.read_input_registers(p.address, p.count).await,
    };
    let what = format!("fc{} {}+{}", p.fc, p.address, p.count);
    res.map_err(|e| bad(format!("read {what} from {target} failed: {e}")))?
        .map_err(|e| {
            bad(format!(
                "inverter returned Modbus exception {e:?} for {what}"
            ))
        })
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/settings/modbus", get(get_modbus).put(put_modbus))
        .route("/collector/status", get(collector_status))
        .route("/modbus/test-read", post(test_read))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert!(valid_host("192.168.1.50"));
        assert!(valid_host("::1"));
        assert!(valid_host("inverter.local"));
        assert!(valid_host("shine-x"));
        assert!(!valid_host(""));
        assert!(!valid_host("bad host"));
        assert!(!valid_host("-x.com"));
        assert!(!valid_host("a..b"));
        assert!(!valid_host("192.168.1.300"));
        assert!(!valid_host("1.2.3"));
        assert!(valid_host("inverter.lan."));
    }
}
