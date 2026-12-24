//! Shortening text for one line.

use super::*;

pub(in super::super) fn capped_join(values: &[String], limit: usize) -> String {
    let mut shown: Vec<String> = values.iter().take(limit).cloned().collect();
    if values.len() > shown.len() {
        shown.push(format!("and {} more", values.len() - shown.len()));
    }
    shown.join(", ")
}

pub(in super::super) fn short(commit: &str) -> &str {
    &commit[..12.min(commit.len())]
}

pub(in super::super) fn short_sha(value: &str) -> &str {
    &value[..12.min(value.len())]
}

pub(in super::super) fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    text.chars()
        .take(width.saturating_sub(1))
        .collect::<String>()
        + "…"
}
