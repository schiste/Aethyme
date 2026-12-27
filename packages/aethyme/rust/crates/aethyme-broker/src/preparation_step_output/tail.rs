//! The tail of a step's output.

use super::*;

/// The last `limit` bytes written to a stream, and how many were written.
#[derive(Debug)]
pub(crate) struct Tail {
    pub(super) bytes: VecDeque<u8>,
    pub(super) seen: u64,
    pub(super) limit: usize,
}

impl Tail {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            bytes: VecDeque::with_capacity(limit.min(4096)),
            seen: 0,
            limit,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) {
        self.seen = self.seen.saturating_add(chunk.len() as u64);
        let keep = &chunk[chunk.len().saturating_sub(self.limit)..];
        self.bytes.extend(keep);
        let excess = self.bytes.len().saturating_sub(self.limit);
        self.bytes.drain(..excess);
    }

    pub(crate) fn contents(&self) -> Vec<u8> {
        self.bytes.iter().copied().collect()
    }

    /// Whether earlier bytes were dropped.
    pub(crate) fn truncated(&self) -> bool {
        self.seen > self.bytes.len() as u64
    }
}
