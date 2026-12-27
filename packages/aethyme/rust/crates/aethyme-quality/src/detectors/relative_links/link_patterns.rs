//! Patterns for Markdown link destinations.

use regex::Regex;
use std::sync::OnceLock;

pub(super) fn markdown_link_pattern() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r#"!?\[[^\]\r\n]*\]\(\s*<?([^\s)>]+)"#).unwrap())
}

pub(super) fn markdown_autolink_pattern() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r"<((?:file://)?[^\s>]+)>").unwrap())
}

pub(super) fn markdown_reference_pattern() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r#"^\s{0,3}\[[^\]\r\n]+\]:\s*<?([^\s>]+)"#).unwrap())
}

pub(super) fn markdown_html_link_pattern() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    CELL.get_or_init(|| Regex::new(r#"(?i)\b(?:href|src)\s*=\s*["']([^"']+)["']"#).unwrap())
}
