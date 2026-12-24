//! Committing and rotating a session.

use super::*;

// ── Typed write wrappers ────────────────────────────────────────────────────
// Thin shims over IndexSession primitives. The mapping is structured ID →
// raw redb key (no sanitization), entity → bincoded value, plus the secondary
// indexes each kind requires. Mirrors the surface of `super::super::super::write`.
//
// These wrappers are intentionally small: each one owns the table/index
// contract for its node kind so the CLI writer cannot forget a secondary index
// when adding a new persisted kind.

pub(in crate::store::redb::graph_store) fn symbol_index_key(name: &str) -> String {
    name.to_ascii_lowercase()
}

pub(in crate::store::redb::graph_store) fn symbol_components(name: &str) -> BTreeSet<String> {
    split_symbol_components(name)
        .into_iter()
        .map(|component| component.to_ascii_lowercase())
        .filter(|component| !component.is_empty())
        .collect()
}

pub(in crate::store::redb::graph_store) fn split_symbol_components(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = name.chars().collect();

    for (idx, ch) in chars.iter().copied().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            continue;
        }

        if current.is_empty() {
            current.push(ch);
            continue;
        }

        let prev = chars[idx - 1];
        let lc_uc = (prev.is_ascii_lowercase() || prev.is_ascii_digit()) && ch.is_ascii_uppercase();
        let acronym_break = prev.is_ascii_uppercase()
            && ch.is_ascii_uppercase()
            && idx + 1 < chars.len()
            && chars[idx + 1].is_ascii_lowercase();
        if lc_uc || acronym_break {
            out.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }

    if !current.is_empty() {
        out.push(current);
    }
    out
}
