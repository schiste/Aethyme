//! Parsing and comparing version strings.

use super::*;

/// Split a version out of anything that contains one.
///
/// Accepts the CLI's own `aethyme 0.7.17 (v0.7.17-3-gabc1234)` as
/// readily as a bare `0.7.17`: the first whitespace-separated token that
/// starts with a digit wins, and each dot-separated component
/// contributes its leading digits. `0.7.17-rc1` and `0.7.17` compare
/// equal, which is the conservative direction for a floor — a release
/// candidate of the version that introduced a subcommand has it.
pub fn parse_version(text: &str) -> Option<Vec<u32>> {
    let token = text
        .split_whitespace()
        .find(|token| token.starts_with(|c: char| c.is_ascii_digit()))?;
    Some(
        token
            .split('.')
            .map(|part| {
                part.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect(),
    )
}

/// Compare component-wise, treating a missing component as zero so
/// `0.8` and `0.8.0` are the same version.
pub fn compare_versions(left: &[u32], right: &[u32]) -> Ordering {
    for index in 0..left.len().max(right.len()) {
        let mine = left.get(index).copied().unwrap_or(0);
        let theirs = right.get(index).copied().unwrap_or(0);
        match mine.cmp(&theirs) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}
