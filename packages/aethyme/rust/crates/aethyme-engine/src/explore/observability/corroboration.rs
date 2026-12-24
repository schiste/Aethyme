//! Corroboration between signals and signal counts.

use super::*;

pub(in crate::explore) fn has_multi_query_symbol_file(symbol_items: &[AnswerItem]) -> bool {
    symbol_items.iter().any(|item| {
        item.evidence
            .get("matched_queries")
            .and_then(|value| value.as_array())
            .is_some_and(|items| items.len() >= 2)
    })
}

pub(in crate::explore) fn has_symbol_text_corroboration(
    symbol_items: &[AnswerItem],
    text_items: &[AnswerItem],
) -> bool {
    let symbol_paths: std::collections::BTreeSet<&str> = symbol_items
        .iter()
        .filter(|item| {
            item.evidence
                .get("matched_queries")
                .and_then(|value| value.as_array())
                .is_some_and(|items| items.len() >= 2)
        })
        .filter_map(|item| item.path.as_deref())
        .collect();
    text_items
        .iter()
        .filter(|item| {
            item.evidence
                .get("matched_terms")
                .and_then(|value| value.as_array())
                .is_some_and(|items| items.len() >= 2)
        })
        .filter_map(|item| item.path.as_deref())
        .any(|path| symbol_paths.contains(path))
}

pub(in crate::explore) fn add_signal_count(
    counts: &mut std::collections::BTreeMap<String, usize>,
    signal: impl Into<String>,
) {
    let signal = signal.into();
    if !signal.trim().is_empty() {
        *counts.entry(signal).or_insert(0) += 1;
    }
}

pub(in crate::explore) fn signal_count_values(
    counts: std::collections::BTreeMap<String, usize>,
    limit: usize,
) -> Vec<serde_json::Value> {
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|(left_signal, left_count), (right_signal, right_count)| {
        right_count
            .cmp(left_count)
            .then_with(|| left_signal.cmp(right_signal))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(signal, count)| serde_json::json!({"signal": signal, "count": count}))
        .collect()
}
