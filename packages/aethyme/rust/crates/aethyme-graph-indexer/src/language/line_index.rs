//! Mapping byte offsets to lines.

use super::*;

impl LineIndex {
    pub fn new(content: &str) -> Self {
        let newline_offsets = content
            .bytes()
            .enumerate()
            .filter_map(|(i, b)| if b == b'\n' { Some(i) } else { None })
            .collect();
        Self {
            newline_offsets,
            content_len: content.len(),
        }
    }

    /// Convert a byte offset to a 1-based line number.
    pub fn line_at(&self, byte_offset: usize) -> u32 {
        let clamped = byte_offset.min(self.content_len);
        let line = self.newline_offsets.partition_point(|&pos| pos < clamped) + 1;
        line as u32
    }
}
