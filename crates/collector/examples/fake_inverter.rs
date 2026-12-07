//! A fake Growatt SPH on Modbus TCP for manual/e2e testing: serves the `registers.yaml`
//! catalog with values from the simulator, refreshed every second.
//!
//!   fake_inverter [port=5020] [registers.yaml]
use std::time::Duration;

use collector::fake::{self, Registers, State};
use collector::simulator::Simulator;
use common::registers::{RegisterFile, Tag};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(5020);
    let file = args.next().unwrap_or_else(|| "registers.yaml".into());
    let tags: Vec<Tag> = RegisterFile::load(&file)?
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
            enabled: true,
            verified: r.verified,
            description: r.description,
            source: "modbus".into(),
            expression: None,
        })
        .collect();
    // Like a real inverter, whole register ranges exist (unused ones read 0); anything
    // beyond them is an illegal address.
    let mut regs = Registers::default();
    for a in (0..=124).chain(1000..=1124).chain(3000..=3249) {
        regs.input.insert(a, 0);
        regs.holding.insert(a, 0);
    }
    let state = State::new(regs);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    println!(
        "fake inverter on port {port} serving {} registers",
        tags.len()
    );
    let server = fake::spawn(listener, state.clone());
    let tz = std::env::var("TZ")
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(chrono_tz::UTC);
    let mut sim = Simulator::with_seed(tz, 7);
    loop {
        let values = sim.step(chrono::Utc::now(), &tags);
        {
            let mut regs = state.regs.lock().expect("lock");
            for (id, v) in values {
                regs.set_tag(&tags[id as usize - 1], v);
            }
        }
        if server.is_finished() {
            anyhow::bail!("server stopped");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}
