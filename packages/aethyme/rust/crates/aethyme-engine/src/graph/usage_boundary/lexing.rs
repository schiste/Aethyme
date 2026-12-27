//! Compacting and comparing text.

use super::*;

pub(super) fn identifier_tokens(line: &str) -> Vec<&str> {
    line.split(|character: char| !is_identifier_char(character))
        .filter(|token| !token.is_empty())
        .collect()
}

pub(super) fn is_ignored_symbol_name(name: &str) -> bool {
    name.starts_with('_') || matches!(name, "__construct" | "__destruct")
}

pub(super) fn strip_line_comment(line: &str) -> &str {
    line.split_once("//")
        .map(|(before, _)| before)
        .unwrap_or(line)
}

pub(super) fn update_brace_depth(current: i32, line: &str) -> i32 {
    let opens = line.chars().filter(|value| *value == '{').count() as i32;
    let closes = line.chars().filter(|value| *value == '}').count() as i32;
    (current + opens - closes).max(0)
}
