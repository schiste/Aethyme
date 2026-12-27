//! Compacting and comparing text.

use super::*;

pub(super) fn compact_code(line: &str) -> String {
    line.chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

pub(super) fn compact_snippet(line: &str) -> String {
    let snippet = line.trim();
    let mut value = snippet.chars().take(160).collect::<String>();
    if snippet.chars().count() > 160 {
        value.push_str("...");
    }
    value
}

pub(super) fn is_identifier_char(value: char) -> bool {
    value.is_ascii_alphanumeric() || value == '_'
}

pub(super) fn dedupe(values: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    values.retain(|value| seen.insert(value.clone()));
}
