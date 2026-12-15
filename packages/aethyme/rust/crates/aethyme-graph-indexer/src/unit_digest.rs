//! The content digest recorded on every `GraphUnit`: BLAKE3 hex over the
//! unit's source bytes, from the first byte of its start line through the
//! newline ending its end line (or end of file).
//!
//! Exposed so a consumer comparing a revision's bytes against a recorded
//! `content_digest` (the broker's proof lane) hashes with exactly the framing
//! the indexer used, instead of re-implementing it.

/// Byte offsets `[start, end)` of 1-based inclusive lines `start_line..=end_line`
/// in `content`; `None` when the range does not fit.
pub fn line_range_offsets(content: &str, start_line: u32, end_line: u32) -> Option<(usize, usize)> {
    let mut line_starts = vec![0usize];
    for (offset, byte) in content.bytes().enumerate() {
        if byte == b'\n' {
            line_starts.push(offset + 1);
        }
    }
    let start_index = start_line.checked_sub(1)? as usize;
    let end_index = end_line.checked_sub(1)? as usize;
    let start = *line_starts.get(start_index)?;
    let end = if let Some(next_line) = line_starts.get(end_index + 1) {
        *next_line
    } else {
        content.len()
    };
    (start <= end && end <= content.len()).then_some((start, end))
}

/// BLAKE3 hex digest of `bytes`, the `GraphUnit.content_digest` encoding.
pub fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The `content_digest` a unit spanning `start_line..=end_line` of `content`
/// would record; `None` when the range does not fit.
pub fn line_range_digest(content: &str, start_line: u32, end_line: u32) -> Option<String> {
    let (start, end) = line_range_offsets(content, start_line, end_line)?;
    Some(digest(&content.as_bytes()[start..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_covers_whole_lines_including_the_final_newline() {
        let content = "a\nbb\nccc\n";
        assert_eq!(line_range_digest(content, 2, 2), Some(digest(b"bb\n")));
        assert_eq!(line_range_digest(content, 2, 3), Some(digest(b"bb\nccc\n")));
        assert_eq!(line_range_digest("x\ny", 2, 2), Some(digest(b"y")));
        assert_eq!(line_range_digest(content, 0, 1), None);
        assert_eq!(line_range_digest(content, 6, 6), None);
    }
}
