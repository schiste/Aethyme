//! The bounded capture of a command's output.

use super::*;

pub(super) const MAX_COORDINATED_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

pub(super) struct OutputCaptureState {
    pub(super) bytes: Vec<u8>,
    pub(super) truncated: bool,
    pub(super) enabled: bool,
    pub(super) limit: usize,
}

impl OutputCaptureState {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            truncated: false,
            enabled: true,
            limit,
        }
    }

    pub(super) fn append(&mut self, chunk: &[u8]) {
        if !self.enabled {
            return;
        }
        let retained = self.limit.saturating_sub(self.bytes.len()).min(chunk.len());
        self.bytes.extend_from_slice(&chunk[..retained]);
        self.truncated |= retained < chunk.len();
    }

    pub(super) fn discard(&mut self) {
        self.enabled = false;
        // Release the allocation too: a timed-out descendant may keep this
        // state alive for an arbitrary time while its inherited pipe stays open.
        self.bytes = Vec::new();
        self.truncated = false;
    }
}
