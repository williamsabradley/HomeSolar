//! A tiny in-process Modbus TCP server that serves a register map. Used by the integration
//! tests and the `fake_inverter` example; reading an address that is not in the map returns
//! the Modbus exception "illegal data address" like a real inverter does.
use std::collections::BTreeMap;
use std::future;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use common::registers::{DType, Tag};
use tokio::net::TcpListener;
use tokio_modbus::server::tcp::{accept_tcp_connection, Server};
use tokio_modbus::server::Service;
use tokio_modbus::{ExceptionCode, Request, Response};

/// Register maps keyed by address: (input registers fc4, holding registers fc3).
#[derive(Debug, Default, Clone)]
pub struct Registers {
    pub input: BTreeMap<u16, u16>,
    pub holding: BTreeMap<u16, u16>,
}

impl Registers {
    /// Store a scaled engineering value for `tag` (inverse of decode + scale).
    pub fn set_tag(&mut self, tag: &Tag, value: f64) {
        let scale = if tag.scale == 0.0 { 1.0 } else { tag.scale };
        let raw = (value / scale).round();
        let words: Vec<u16> = match tag.dtype() {
            DType::U16 => vec![raw.clamp(0.0, 65535.0) as u16],
            DType::I16 => vec![raw.clamp(-32768.0, 32767.0) as i16 as u16],
            DType::U32 => {
                let v = raw.clamp(0.0, u32::MAX as f64) as u32;
                vec![(v >> 16) as u16, v as u16]
            }
            DType::I32 => {
                let v = raw.clamp(i32::MIN as f64, i32::MAX as f64) as i32 as u32;
                vec![(v >> 16) as u16, v as u16]
            }
        };
        let map = if tag.fc == 3 {
            &mut self.holding
        } else {
            &mut self.input
        };
        let Ok(base) = u16::try_from(tag.address) else {
            return;
        };
        for (i, w) in words.into_iter().enumerate() {
            if let Some(a) = base.checked_add(i as u16) {
                map.insert(a, w);
            }
        }
    }
}

pub type Shared = Arc<Mutex<Registers>>;

/// Shared state of a fake inverter: its registers, and a `mute` switch that makes it stop
/// answering requests (to simulate a hung dongle).
#[derive(Debug, Default, Clone)]
pub struct State {
    pub regs: Shared,
    pub mute: Arc<AtomicBool>,
}

impl State {
    pub fn new(regs: Registers) -> Self {
        Self {
            regs: Arc::new(Mutex::new(regs)),
            mute: Arc::default(),
        }
    }
    pub fn set_mute(&self, mute: bool) {
        self.mute.store(mute, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct FakeService {
    state: State,
}

fn read(map: &BTreeMap<u16, u16>, addr: u16, qty: u16) -> Result<Vec<u16>, ExceptionCode> {
    if qty == 0 || qty > 125 {
        return Err(ExceptionCode::IllegalDataValue);
    }
    (0..qty)
        .map(|i| {
            addr.checked_add(i)
                .and_then(|a| map.get(&a).copied())
                .ok_or(ExceptionCode::IllegalDataAddress)
        })
        .collect()
}

impl Service for FakeService {
    type Request = Request<'static>;
    type Response = Option<Response>;
    type Exception = ExceptionCode;
    type Future = future::Ready<Result<Option<Response>, ExceptionCode>>;

    fn call(&self, req: Self::Request) -> Self::Future {
        if self.state.mute.load(Ordering::SeqCst) {
            return future::ready(Ok(None));
        }
        let regs = self.state.regs.lock().expect("registers lock");
        let res = match req {
            Request::ReadInputRegisters(a, q) => {
                read(&regs.input, a, q).map(Response::ReadInputRegisters)
            }
            Request::ReadHoldingRegisters(a, q) => {
                read(&regs.holding, a, q).map(Response::ReadHoldingRegisters)
            }
            _ => Err(ExceptionCode::IllegalFunction),
        };
        future::ready(res.map(Some))
    }
}

/// Serve `state` on `listener` until the returned task is aborted. (Connections that are
/// already open keep being served; mute the state to make them hang.)
pub fn spawn(listener: TcpListener, state: State) -> tokio::task::JoinHandle<io::Result<()>> {
    tokio::spawn(async move {
        let server = Server::new(listener);
        let on_connected = move |stream, addr: SocketAddr| {
            let svc = FakeService {
                state: state.clone(),
            };
            async move { accept_tcp_connection(stream, addr, move |_| Ok(Some(svc.clone()))) }
        };
        server
            .serve(&on_connected, |e| tracing::debug!("fake inverter: {e}"))
            .await
    })
}
