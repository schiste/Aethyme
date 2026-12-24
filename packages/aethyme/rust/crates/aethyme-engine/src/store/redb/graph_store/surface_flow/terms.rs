//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn push_unique_edge_kind(
    values: &mut Vec<EdgeKind>,
    value: EdgeKind,
) {
    if !values.contains(&value) {
        values.push(value);
        values.sort();
    }
}

pub(in crate::store::redb::graph_store) fn bounded_query_terms<S: AsRef<str>>(
    tokens: &[S],
) -> Vec<String> {
    let mut terms = Vec::new();
    for raw in tokens {
        let trimmed = raw.as_ref().trim();
        if trimmed.len() >= 2 {
            push_unique_string(&mut terms, trimmed.to_string());
        }
        for token in symbol_query_tokens(trimmed) {
            if token.len() >= 2 {
                push_unique_string(&mut terms, token);
            }
        }
    }
    terms
}

pub(in crate::store::redb::graph_store) fn node_text_matches_term(
    node: &NodeDisplay,
    term: &str,
) -> bool {
    let needle = symbol_index_key(term);
    if needle.is_empty() {
        return false;
    }
    let mut haystack = format!("{} {}", node.display, node.name).to_ascii_lowercase();
    if let Some(path) = &node.path {
        haystack.push(' ');
        haystack.push_str(&path.to_ascii_lowercase());
    }
    haystack.contains(needle.as_str())
}
