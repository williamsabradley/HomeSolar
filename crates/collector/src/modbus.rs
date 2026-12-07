//! Modbus TCP reader for the Growatt SPH.
//!
//! Enabled tags are grouped into contiguous block reads (at most 125 registers, one function
//! code per block, small gaps merged) and decoded. A block that fails with a Modbus exception
//! (e.g. illegal data address) is skipped for this poll and reported, without dropping the
//! connection. Transport/protocol errors and timeouts abort the poll so the caller reconnects.
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::Duration;

use anyhow::Context;
use common::registers::Tag;
use tokio_modbus::client::{tcp, Context as MbContext, Reader};
use tokio_modbus::Slave;

use crate::sanity;

/// Maximum registers per read request (Modbus spec limit for fc 3/4).
pub const MAX_BLOCK: u16 = 125;
/// Gaps up to this many registers between tags are read through rather than split.
pub const MAX_GAP: u16 = 10;

/// Connection tuning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Timeout for the TCP connect and for every individual read request.
    pub timeout: Duration,
    /// Pause between consecutive requests (Growatt WiFi/LAN dongles dislike rapid requests).
    pub request_delay: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(3),
            request_delay: Duration::from_millis(50),
        }
    }
}

/// A block read: function code, start address, register count, and the tags it covers.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub fc: u8,
    pub start: u16,
    pub count: u16,
    pub tags: Vec<usize>,
}

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fc{} {}+{}", self.fc, self.start, self.count)
    }
}

/// An error confined to one block (the rest of the poll succeeded).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct BlockError {
    pub block: String,
    pub error: String,
}

/// Result of a poll that kept its connection.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReadOutcome {
    /// (tag_id, scaled value) for every tag that was read and decoded to a valid value.
    pub values: Vec<(i32, f64)>,
    /// Blocks skipped due to Modbus exceptions.
    pub errors: Vec<BlockError>,
    /// Number of tags dropped because the raw value was a sentinel (e.g. 0xFFFF).
    pub invalid: usize,
}

/// Plan block reads for the given tags (indexes into `tags`). Tags with a function code other
/// than 3 (holding) are read as input registers (fc 4). Tags whose address does not fit in the
/// 16-bit register space are ignored.
pub fn plan_blocks(tags: &[Tag]) -> Vec<Block> {
    plan_blocks_for(tags, 0..tags.len())
}

/// Function code a tag is read with: 3 (holding) or 4 (input, the default).
pub fn fc_of(t: &Tag) -> u8 {
    if t.fc == 3 {
        3
    } else {
        4
    }
}

/// Like [`plan_blocks`] but only for the tags at the given indexes.
pub fn plan_blocks_for(tags: &[Tag], subset: impl IntoIterator<Item = usize>) -> Vec<Block> {
    let mut idx: Vec<usize> = subset
        .into_iter()
        .filter(|&i| {
            let t = &tags[i];
            t.address >= 0 && t.address as u32 + t.dtype().words() as u32 <= u16::MAX as u32 + 1
        })
        .collect();
    idx.sort_by_key(|&i| (fc_of(&tags[i]), tags[i].address));
    let mut blocks: Vec<Block> = Vec::new();
    for i in idx {
        let t = &tags[i];
        let fc = fc_of(t);
        let start = t.address as u32;
        let end = start + t.dtype().words() as u32;
        match blocks.last_mut() {
            Some(b)
                if b.fc == fc
                    && start <= b.start as u32 + b.count as u32 + MAX_GAP as u32
                    && end - b.start as u32 <= MAX_BLOCK as u32 =>
            {
                b.count = b.count.max((end - b.start as u32) as u16);
                b.tags.push(i);
            }
            _ => blocks.push(Block {
                fc,
                start: start as u16,
                count: (end - start) as u16,
                tags: vec![i],
            }),
        }
    }
    blocks
}

/// `raw * scale`, rounded to 9 decimals to drop binary floating-point noise
/// (e.g. 319 * 0.1 = 31.900000000000002 -> 31.9).
pub fn scaled(raw: f64, scale: f64) -> f64 {
    ((raw * scale) * 1e9).round() / 1e9
}

/// Decode the tags of one block from its register words, appending valid scaled values.
/// Returns the number of tags dropped as invalid (sentinel / short read).
pub fn decode_block(b: &Block, words: &[u16], tags: &[Tag], out: &mut Vec<(i32, f64)>) -> usize {
    let mut invalid = 0;
    for &i in &b.tags {
        let t = &tags[i];
        let off = (t.address as u32 - b.start as u32) as usize;
        let n = t.dtype().words() as usize;
        match words
            .get(off..off + n)
            .and_then(|w| sanity::decode(t.dtype(), w))
        {
            Some(raw) => out.push((t.id, scaled(raw, t.scale))),
            None => {
                tracing::debug!(tag = %t.key, "discarding invalid raw value");
                invalid += 1;
            }
        }
    }
    invalid
}

/// After this many polls, tags that previously failed with an exception are tried again.
pub const RETRY_BAD_EVERY: u64 = 60;

/// (fc, address, words) of a single tag read.
type TagAddr = (u8, u16, u16);

fn tag_addr(t: &Tag) -> TagAddr {
    (fc_of(t), t.address as u16, t.dtype().words())
}

pub struct Client {
    ctx: MbContext,
    opts: Options,
    requests: u64,
    polls: u64,
    /// Tag addresses the device rejected with an exception, and the error. They are left out
    /// of block plans so one unsupported register does not take down its neighbours.
    bad: HashMap<TagAddr, String>,
    /// Tags whose merged block failed but which read fine alone: read singly from now on.
    solo: HashSet<TagAddr>,
}

impl Client {
    pub async fn connect(
        host: &str,
        port: u16,
        unit_id: u8,
        opts: Options,
    ) -> anyhow::Result<Self> {
        let addr = tokio::time::timeout(opts.timeout, tokio::net::lookup_host((host, port)))
            .await
            .context("dns timeout")??
            .next()
            .context("no address for host")?;
        let ctx = tokio::time::timeout(opts.timeout, tcp::connect_slave(addr, Slave(unit_id)))
            .await
            .context("connect timeout")?
            .with_context(|| format!("connect {addr}"))?;
        tracing::info!("connected to inverter at {addr} unit {unit_id}");
        Ok(Self {
            ctx,
            opts,
            requests: 0,
            polls: 0,
            bad: HashMap::new(),
            solo: HashSet::new(),
        })
    }

    async fn read_block(&mut self, b: &Block) -> anyhow::Result<Result<Vec<u16>, String>> {
        if self.requests > 0 && !self.opts.request_delay.is_zero() {
            tokio::time::sleep(self.opts.request_delay).await;
        }
        self.requests += 1;
        let fut = async {
            match b.fc {
                3 => self.ctx.read_holding_registers(b.start, b.count).await,
                _ => self.ctx.read_input_registers(b.start, b.count).await,
            }
        };
        let res = tokio::time::timeout(self.opts.timeout, fut)
            .await
            .with_context(|| format!("read timeout at {b}"))?
            .with_context(|| format!("read {b}"))?;
        Ok(res.map_err(|e| format!("modbus exception: {e}")))
    }

    /// Read all `tags`. `Err` means the connection is unusable (IO, protocol error or timeout)
    /// and should be dropped. Modbus exceptions are reported in the outcome: a multi-tag block
    /// that fails is re-read tag by tag, and tags that fail on their own are remembered and
    /// skipped (retried every [`RETRY_BAD_EVERY`] polls).
    pub async fn read_tags(&mut self, tags: &[Tag]) -> anyhow::Result<ReadOutcome> {
        self.polls += 1;
        if self.polls.is_multiple_of(RETRY_BAD_EVERY) {
            self.bad.clear();
            self.solo.clear();
        }
        let mut out = ReadOutcome::default();
        let (good, bad): (Vec<usize>, Vec<usize>) =
            (0..tags.len()).partition(|&i| !self.bad.contains_key(&tag_addr(&tags[i])));
        for i in bad {
            let t = &tags[i];
            let b = single(tags, i);
            out.errors.push(BlockError {
                block: format!("{b} ({})", t.key),
                error: self.bad[&tag_addr(t)].clone(),
            });
        }
        let (solo, merge): (Vec<usize>, Vec<usize>) = good
            .into_iter()
            .partition(|&i| self.solo.contains(&tag_addr(&tags[i])));
        let mut plan = plan_blocks_for(tags, merge);
        plan.extend(solo.into_iter().map(|i| single(tags, i)));
        for b in plan {
            match self.read_block(&b).await? {
                Ok(words) => out.invalid += decode_block(&b, &words, tags, &mut out.values),
                Err(error) if b.tags.len() > 1 => {
                    tracing::debug!("block {b} failed ({error}); reading its tags one by one");
                    for &i in &b.tags {
                        let one = single(tags, i);
                        match self.read_block(&one).await? {
                            Ok(words) => {
                                self.solo.insert(tag_addr(&tags[i]));
                                out.invalid += decode_block(&one, &words, tags, &mut out.values)
                            }
                            Err(error) => self.mark_bad(tags, i, &one, error, &mut out),
                        }
                    }
                }
                Err(error) => self.mark_bad(tags, b.tags[0], &b, error, &mut out),
            }
        }
        Ok(out)
    }

    fn mark_bad(
        &mut self,
        tags: &[Tag],
        i: usize,
        b: &Block,
        error: String,
        out: &mut ReadOutcome,
    ) {
        let t = &tags[i];
        tracing::warn!("tag {} at {b} rejected by device: {error}", t.key);
        self.bad.insert(tag_addr(t), error.clone());
        out.errors.push(BlockError {
            block: format!("{b} ({})", t.key),
            error,
        });
    }

    /// Read raw registers (used by tests and diagnostics).
    pub async fn read_raw(
        &mut self,
        fc: u8,
        start: u16,
        count: u16,
    ) -> anyhow::Result<Result<Vec<u16>, String>> {
        let b = Block {
            fc,
            start,
            count,
            tags: Vec::new(),
        };
        self.read_block(&b).await
    }
}

fn single(tags: &[Tag], i: usize) -> Block {
    let t = &tags[i];
    Block {
        fc: fc_of(t),
        start: t.address as u16,
        count: t.dtype().words(),
        tags: vec![i],
    }
}

/// Exponential reconnect backoff: 1 s, 2 s, 4 s … capped at 60 s.
#[derive(Debug, Clone)]
pub struct Backoff {
    failures: u32,
    min: Duration,
    max: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new(Duration::from_secs(1), Duration::from_secs(60))
    }
}

impl Backoff {
    pub fn new(min: Duration, max: Duration) -> Self {
        Self {
            failures: 0,
            min,
            max,
        }
    }
    /// Record a failure and return how long to wait before the next attempt.
    pub fn fail(&mut self) -> Duration {
        let d = self
            .min
            .saturating_mul(1u32 << self.failures.min(20))
            .min(self.max);
        self.failures = self.failures.saturating_add(1);
        d
    }
    pub fn reset(&mut self) {
        self.failures = 0;
    }
    pub fn failures(&self) -> u32 {
        self.failures
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn tag(id: i32, fc: i16, address: i32, dtype: &str) -> Tag {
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

    #[test]
    fn separates_function_codes() {
        let tags = vec![
            tag(1, 3, 0, "u16"),
            tag(2, 4, 0, "u16"),
            tag(3, 4, 1, "u16"),
            tag(4, 3, 1, "u16"),
        ];
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].fc, b[0].start, b[0].count), (3, 0, 2));
        assert_eq!(b[0].tags, vec![0, 3]);
        assert_eq!((b[1].fc, b[1].start, b[1].count), (4, 0, 2));
        assert_eq!(b[1].tags, vec![1, 2]);
    }

    #[test]
    fn unknown_fc_read_as_input() {
        let tags = vec![tag(1, 0, 5, "u16"), tag(2, 4, 6, "u16")];
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].fc, b[0].start, b[0].count), (4, 5, 2));
    }

    #[test]
    fn respects_125_register_limit() {
        // Tags every 5 registers 0..=125: 0..=124 fits exactly (125 registers); 125 must
        // start a new block.
        let tags: Vec<Tag> = (0..=25).map(|i| tag(i, 4, i * 5, "u16")).collect();
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].start, b[0].count), (0, 121));
        assert_eq!((b[1].start, b[1].count), (125, 1));
        let mut tags: Vec<Tag> = (0..=24).map(|i| tag(i, 4, i * 5, "u16")).collect();
        tags.push(tag(99, 4, 124, "u16"));
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].start, b[0].count), (0, 125));

        // A u32 straddling the limit moves to the next block whole.
        let mut tags: Vec<Tag> = (0..=24).map(|i| tag(i, 4, i * 5, "u16")).collect();
        tags.push(tag(99, 4, 124, "u32"));
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 2);
        assert_eq!((b[1].start, b[1].count), (124, 2));

        // Many dense tags never exceed the limit.
        let tags: Vec<Tag> = (0..400).map(|a| tag(a, 4, a, "u16")).collect();
        let b = plan_blocks(&tags);
        assert!(b.iter().all(|b| b.count <= MAX_BLOCK));
        assert_eq!(b.iter().map(|b| b.tags.len()).sum::<usize>(), 400);
        assert_eq!(b.len(), 4);
    }

    #[test]
    fn merges_small_gaps_only() {
        // Block 0..2 ends at 2; a tag at 2+MAX_GAP is merged, one further is not.
        let tags = vec![tag(1, 4, 0, "u32"), tag(2, 4, 2 + MAX_GAP as i32, "u16")];
        assert_eq!(plan_blocks(&tags).len(), 1);
        let tags = vec![tag(1, 4, 0, "u32"), tag(2, 4, 3 + MAX_GAP as i32, "u16")];
        assert_eq!(plan_blocks(&tags).len(), 2);
    }

    #[test]
    fn overlapping_tags_share_block() {
        let tags = vec![tag(1, 4, 10, "u32"), tag(2, 4, 11, "u16")];
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].start, b[0].count), (10, 2));
    }

    #[test]
    fn ignores_out_of_range_addresses() {
        let tags = vec![
            tag(1, 4, -1, "u16"),
            tag(2, 4, 65535, "u32"),
            tag(3, 4, 65535, "u16"),
        ];
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].tags, vec![2]);
    }

    #[test]
    fn decodes_block_values() {
        let mut tags = vec![
            tag(1, 4, 100, "u16"),
            tag(2, 4, 101, "i32"),
            tag(3, 4, 103, "i16"),
            tag(4, 4, 104, "u32"),
            tag(5, 4, 106, "u16"),
        ];
        tags[3].scale = 0.1;
        assert_eq!(scaled(319.0, 0.1), 31.9);
        let b = plan_blocks(&tags);
        assert_eq!(b.len(), 1);
        // u16 1234 | i32 -100000 | i16 -5 | u32 70000 (x0.1) | u16 sentinel 0xFFFF
        let neg = (-100000i32) as u32;
        let words = [
            1234,
            (neg >> 16) as u16,
            neg as u16,
            (-5i16) as u16,
            1,
            4464,
            0xFFFF,
        ];
        let mut out = Vec::new();
        let invalid = decode_block(&b[0], &words, &tags, &mut out);
        assert_eq!(invalid, 1);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], (1, 1234.0));
        assert_eq!(out[1], (2, -100000.0));
        assert_eq!(out[2], (3, -5.0));
        assert_eq!(out[3].0, 4);
        assert!((out[3].1 - 7000.0).abs() < 1e-9);
    }

    #[test]
    fn decode_short_read_is_invalid() {
        let tags = vec![tag(1, 4, 0, "u16"), tag(2, 4, 1, "u32")];
        let b = plan_blocks(&tags);
        let mut out = Vec::new();
        assert_eq!(decode_block(&b[0], &[7, 1], &tags, &mut out), 1);
        assert_eq!(out, vec![(1, 7.0)]);
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut b = Backoff::default();
        let secs: Vec<u64> = (0..9).map(|_| b.fail().as_secs()).collect();
        assert_eq!(secs, vec![1, 2, 4, 8, 16, 32, 60, 60, 60]);
        for _ in 0..100 {
            assert_eq!(b.fail().as_secs(), 60);
        }
        b.reset();
        assert_eq!(b.failures(), 0);
        assert_eq!(b.fail().as_secs(), 1);
    }
}
