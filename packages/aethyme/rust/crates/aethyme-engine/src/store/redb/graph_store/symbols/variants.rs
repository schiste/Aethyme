//! Task anchor and usage-boundary candidates.

use super::*;

pub(in crate::store::redb::graph_store) fn symbol_query_exact_variants(query: &str) -> Vec<String> {
    let trimmed = query.trim();
    let mut variants = Vec::new();
    push_unique_string(&mut variants, trimmed.to_string());

    let components = split_symbol_components(trimmed);
    if !components.is_empty() {
        push_unique_string(&mut variants, components.join("_"));
        push_unique_string(&mut variants, components.join(""));
        for component in components {
            push_unique_string(&mut variants, component);
        }
    }
    variants
}

pub(in crate::store::redb::graph_store) fn symbol_query_index_variants(
    query: &str,
    tokens: &[String],
) -> Vec<String> {
    let mut variants = Vec::new();
    push_unique_string(&mut variants, symbol_index_key(query.trim()));
    if !tokens.is_empty() {
        push_unique_string(&mut variants, tokens.join("_"));
        push_unique_string(&mut variants, tokens.join(""));
        for token in tokens {
            push_unique_string(&mut variants, token.clone());
        }
    }
    variants
}

pub(in crate::store::redb::graph_store) fn shares_stem(left: &str, right: &str) -> bool {
    if left.len() < MIN_STEM_LEN || right.len() < MIN_STEM_LEN {
        return false;
    }
    let left_prefix = left.chars().take(MIN_STEM_LEN).collect::<String>();
    let right_prefix = right.chars().take(MIN_STEM_LEN).collect::<String>();
    left_prefix.eq_ignore_ascii_case(&right_prefix)
}

pub(in crate::store::redb::graph_store) fn basename_without_extension(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .split('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}
