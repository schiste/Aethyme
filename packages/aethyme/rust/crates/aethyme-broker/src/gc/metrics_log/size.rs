//! How many bytes a trim would keep.

use super::*;

pub(in super::super) fn retained_metric_bytes_until(
    bytes: &[u8],
    cutoff: i64,
    deadline: Option<Instant>,
) -> Option<(Vec<u8>, bool, usize)> {
    let mut after = Vec::with_capacity(bytes.len());
    let mut removed = false;
    let mut malformed_lines = 0_usize;
    for line in bytes.split_inclusive(|byte| *byte == b'\n') {
        if deadline_expired(deadline) {
            return None;
        }
        match metric_row_verdict(line, cutoff) {
            (true, _) => removed = true,
            (false, Some(_)) => after.extend_from_slice(line),
            (false, None) => {
                malformed_lines = malformed_lines.saturating_add(1);
                after.extend_from_slice(line);
            }
        }
    }
    Some((after, removed, malformed_lines))
}

#[cfg(test)]
pub(in super::super) fn retained_metric_bytes(bytes: &[u8], cutoff: i64) -> Vec<u8> {
    retained_metric_bytes_until(bytes, cutoff, None)
        .expect("an unbounded metrics rewrite completes")
        .0
}

pub(in super::super) fn repo_relative(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}
