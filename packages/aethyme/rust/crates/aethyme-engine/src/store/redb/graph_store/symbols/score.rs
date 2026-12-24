//! Task anchor and usage-boundary candidates.

use super::*;

pub(in crate::store::redb::graph_store) fn score_symbol_candidate(
    symbol: &SymbolLookup,
    query: &str,
    tokens: &[String],
    area_name: Option<&str>,
    mut signals: SymbolMatchSignals,
) -> (i32, SymbolMatchSignals) {
    let exact_variants = symbol_query_exact_variants(query);
    let index_variants = symbol_query_index_variants(query, tokens);
    let name_lower = symbol.name.to_ascii_lowercase();
    signals.exact |= exact_variants.contains(&symbol.name);
    signals.case_insensitive |= index_variants.contains(&name_lower);

    let component_lowers = split_symbol_components(symbol.name.as_str())
        .into_iter()
        .map(|component| component.to_ascii_lowercase())
        .collect::<Vec<_>>();

    let mut name_matched_tokens = Vec::new();
    for token in tokens {
        let component_match = component_lowers
            .iter()
            .any(|component| component == token || shares_stem(component, token));
        if component_match {
            signals.component = true;
        }
        if name_lower.starts_with(token)
            || component_lowers
                .iter()
                .any(|component| component.starts_with(token))
        {
            signals.prefix = true;
        }
        if (name_lower == *token || name_lower.contains(token.as_str()) || component_match)
            && !name_matched_tokens.contains(token)
        {
            name_matched_tokens.push(token.clone());
        }
    }

    let name_score = match name_matched_tokens.len() {
        0 => 0,
        matched => NAME_BASE + NAME_COMPOUND_PER_EXTRA * (matched as i32 - 1),
    };

    let path_lower = symbol.path.to_ascii_lowercase();
    let path_matched = tokens
        .iter()
        .filter(|token| token.len() >= MIN_STEM_LEN && path_lower.contains(token.as_str()))
        .count();
    if path_matched > 0 {
        signals.path = true;
    }
    let path_score = path_matched as i32 * PATH_PER_TOKEN;

    let area_matched = area_name
        .map(|area| {
            tokens
                .iter()
                .filter(|token| token.len() >= MIN_STEM_LEN && area.contains(token.as_str()))
                .count()
        })
        .unwrap_or(0);
    if area_matched > 0 {
        signals.area = true;
    }
    let area_score = area_matched as i32 * AREA_PER_TOKEN;

    let basename_lower = basename_without_extension(symbol.path.as_str());
    if !basename_lower.is_empty() && tokens.contains(&basename_lower) {
        signals.basename = true;
    }
    let basename_score = if signals.basename {
        BASENAME_EXACT_BONUS
    } else {
        0
    };

    let rank = name_score + path_score + area_score + basename_score;
    let fallback_rank = if rank == 0 {
        i32::from(signals.signal_count()) * 10
    } else {
        0
    };
    (rank + fallback_rank, signals)
}

pub(in crate::store::redb::graph_store) fn symbol_candidate_allowed(
    symbol: &SymbolLookup,
    options: &SymbolMatchOptions,
) -> bool {
    if let Some(kind) = options.kind
        && symbol.kind != kind
    {
        return false;
    }
    if let Some(prefix) = &options.path_prefix
        && !symbol.path.starts_with(prefix)
    {
        return false;
    }
    if let Some(area_id) = &options.area_id
        && symbol.area_id.as_deref() != Some(area_id.as_str())
    {
        return false;
    }
    true
}

pub(in crate::store::redb::graph_store) fn add_symbol_candidates_for_ids(
    txn: &ReadTransaction,
    ids: BTreeSet<String>,
    candidates: &mut BTreeMap<String, SymbolCandidate>,
    signals: SymbolMatchSignals,
    options: &SymbolMatchOptions,
) -> Result<(), GraphStoreError> {
    for id in ids {
        let Some(node) = get_node_in_txn(txn, &id)? else {
            continue;
        };
        let Some(symbol) = symbol_lookup_from_node(node) else {
            continue;
        };
        if symbol_candidate_allowed(&symbol, options) {
            merge_symbol_candidate(candidates, symbol, signals);
        }
        if candidates.len() >= options.limit.saturating_mul(4).max(options.limit) {
            break;
        }
    }
    Ok(())
}
