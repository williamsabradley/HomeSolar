//! Minimal Modbus TCP reader. Groups enabled tags into contiguous blocks (<=125 registers)
//! per function code and decodes values.
use std::time::Duration;

use anyhow::Context;
use common::registers::Tag;
use tokio_modbus::client::{tcp, Context as MbContext, Reader};
use tokio_modbus::Slave;

pub struct Client {
    ctx: MbContext,
}

const MAX_BLOCK: u16 = 125;
const MAX_GAP: u16 = 10;
const TIMEOUT: Duration = Duration::from_secs(5);

/// A block read: function code, start address, register count, and the tags it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub fc: u8,
    pub start: u16,
    pub count: u16,
    pub tags: Vec<usize>,
}

/// Plan block reads for the given tags (indexes into `tags`).
pub fn plan_blocks(tags: &[Tag]) -> Vec<Block> {
    let mut idx: Vec<usize> = (0..tags.len()).collect();
    idx.sort_by_key(|&i| (tags[i].fc, tags[i].address));
    let mut blocks: Vec<Block> = Vec::new();
    for i in idx {
        let t = &tags[i];
        let (fc, start, end) = (
            t.fc as u8,
            t.address as u16,
            t.address as u16 + t.dtype().words(),
        );
        match blocks.last_mut() {
            Some(b)
                if b.fc == fc
                    && start <= b.start + b.count + MAX_GAP
                    && end - b.start <= MAX_BLOCK =>
            {
                b.count = b.count.max(end - b.start);
                b.tags.push(i);
            }
            _ => blocks.push(Block {
                fc,
                start,
                count: end - start,
                tags: vec![i],
            }),
        }
    }
    blocks
}

impl Client {
    pub async fn connect(host: &str, port: u16, unit_id: u8) -> anyhow::Result<Self> {
        let addr = tokio::net::lookup_host((host, port))
            .await?
            .next()
            .context("no address for host")?;
        let ctx = tokio::time::timeout(TIMEOUT, tcp::connect_slave(addr, Slave(unit_id)))
            .await
            .context("connect timeout")??;
        tracing::info!("connected to inverter at {addr} unit {unit_id}");
        Ok(Self { ctx })
    }

    pub async fn read_tags(&mut self, tags: &[Tag]) -> anyhow::Result<Vec<(i32, f64)>> {
        let mut out = Vec::with_capacity(tags.len());
        for b in plan_blocks(tags) {
            let fut = async {
                match b.fc {
                    3 => self.ctx.read_holding_registers(b.start, b.count).await,
                    _ => self.ctx.read_input_registers(b.start, b.count).await,
                }
            };
            let words = tokio::time::timeout(TIMEOUT, fut)
                .await
                .context("read timeout")?
                .with_context(|| format!("fc{} {}+{}", b.fc, b.start, b.count))?
                .map_err(|e| {
                    anyhow::anyhow!(
                        "modbus exception {e:?} at fc{} {}+{}",
                        b.fc,
                        b.start,
                        b.count
                    )
                })?;
            for &i in &b.tags {
                let t = &tags[i];
                let off = (t.address as u16 - b.start) as usize;
                if let Some(raw) = t.dtype().decode(&words[off..]) {
                    out.push((t.id, raw * t.scale));
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: i32, fc: i16, address: i32, dtype: &str) -> Tag {
        Tag {
            id,
            key: format!("t{id}"),
            name: String::new(),
            grp: String::new(),
            address,
            fc,
            dtype: dtype.into(),
            scale: 1.0,
            unit: String::new(),
            kind: "gauge".into(),
            enabled: true,
            verified: true,
            description: String::new(),
            source: "modbus".into(),
            expression: None,
        }
    }

    #[test]
    fn groups_contiguous_and_splits_far() {
        let tags = vec![
            tag(1, 4, 0, "u16"),
            tag(2, 4, 1, "u32"),
            tag(3, 4, 35, "u32"),
            tag(4, 4, 1009, "u32"),
        ];
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 3);
        assert_eq!((b[0].start, b[0].count), (0, 3));
        assert_eq!((b[1].start, b[1].count), (35, 2));
        assert_eq!((b[2].start, b[2].count), (1009, 2));
    }
}
