//! Short names, lists and plurals.

use super::*;

/// Name of the tier of a combined test rank.
pub(super) fn tier_name(rank: u8) -> &'static str {
    match rank / 8 {
        0 => "import",
        1 => "data",
        _ => "data_2hop",
    }
}

/// A path as it is printed (see [`main_graph::printable_path`]), then the
/// front is trimmed to fit.
pub(super) fn short(path: &str) -> String {
    const KEEP: usize = 48;
    let safe = main_graph::printable_path(path);
    if safe.chars().count() <= KEEP {
        return safe;
    }
    let tail: String = safe
        .chars()
        .rev()
        .take(KEEP - 1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("\u{2026}{tail}")
}

pub(super) fn list(paths: &[String], shown: usize) -> String {
    let head: Vec<String> = paths.iter().take(shown).map(|path| short(path)).collect();
    let more = paths.len().saturating_sub(shown);
    if more > 0 {
        format!("{} (+{more})", head.join(", "))
    } else {
        head.join(", ")
    }
}

pub(super) fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}
