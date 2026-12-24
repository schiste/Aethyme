//! Finding and compacting lines.

use super::*;

pub(in crate::surface_flow) fn find_line(content: &str, needle: &str) -> Option<u32> {
    let needle = needle.to_ascii_lowercase();
    content
        .lines()
        .enumerate()
        .find(|(_, line)| line.to_ascii_lowercase().contains(&needle))
        .map(|(idx, _)| (idx + 1) as u32)
}

pub(in crate::surface_flow) fn compact_name(value: &str) -> String {
    let mut out = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.len() > 120 {
        out.truncate(120);
    }
    out
}
