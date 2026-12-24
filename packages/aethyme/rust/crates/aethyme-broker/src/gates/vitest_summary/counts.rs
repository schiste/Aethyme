//! Counts and terminal escapes.

use super::*;

pub(super) fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_digit())
}

/// Parse `2 failed | 1720 passed | 3 skipped (1725)`: known states in vitest's
/// own order, each once and above zero, adding up to the total, some failed.
pub(super) fn failed_counts(text: &str) -> bool {
    const STATES: [&str; 5] = ["failed", "passed", "expected fail", "skipped", "todo"];

    let Some((states, total)) = text
        .strip_suffix(')')
        .and_then(|rest| rest.split_once(" ("))
        .and_then(|(states, total)| Some((states, parse_count(total)?)))
    else {
        return false;
    };
    let mut next_state = 0;
    let mut sum = 0_u64;
    let mut failed = false;
    for part in states.split(" | ") {
        let Some((count, name)) = part
            .split_once(' ')
            .and_then(|(count, name)| Some((parse_count(count)?, name)))
        else {
            return false;
        };
        let Some(offset) = STATES[next_state..].iter().position(|state| *state == name) else {
            return false;
        };
        failed |= next_state + offset == 0;
        next_state += offset + 1;
        let Some(added) = sum.checked_add(count) else {
            return false;
        };
        sum = added;
    }
    failed && sum == total
}

pub(super) fn parse_count(text: &str) -> Option<u64> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|count| *count > 0)
}

/// Remove CSI sequences (colors). Any other escape stays and fails the match.
pub(super) fn strip_csi(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("\u{1b}[") {
        plain.push_str(&rest[..start]);
        let body = &rest[start + 2..];
        match body.find(|c: char| !(' '..='?').contains(&c)) {
            Some(end) if body[end..].starts_with(|c: char| ('@'..='~').contains(&c)) => {
                rest = &body[end + 1..];
            }
            _ => {
                plain.push_str("\u{1b}[");
                rest = body;
            }
        }
    }
    plain.push_str(rest);
    plain
}
