//! Task anchor and usage-boundary candidates.

use super::*;

pub(in crate::store::redb::graph_store) fn find_symbols_from<D: ReadableDatabase>(
    db: &D,
    name: &str,
    kind: Option<StoredNodeKind>,
) -> Result<Vec<SymbolLookup>, GraphStoreError> {
    if matches!(
        kind,
        Some(
            StoredNodeKind::File
                | StoredNodeKind::Repository
                | StoredNodeKind::Directory
                | StoredNodeKind::Area
                | StoredNodeKind::Doc
                | StoredNodeKind::Config
                | StoredNodeKind::Unresolved
        )
    ) {
        return Ok(Vec::new());
    }

    let key = symbol_index_key(name);
    let ids = {
        let txn = db.begin_read()?;
        let t = txn.open_multimap_table(SYMBOL_BY_NAME)?;
        let mut ids = BTreeSet::new();
        for row in t.get(key.as_str())? {
            ids.insert(row?.value().to_string());
        }
        ids
    };

    let txn = db.begin_read()?;
    let mut out = Vec::new();
    for id in ids {
        let Some(node) = get_node_in_txn(&txn, &id)? else {
            continue;
        };
        if let Some(expected) = kind
            && node.kind() != expected
        {
            continue;
        }
        if let Some(symbol) = symbol_lookup_from_node(node) {
            out.push(symbol);
        }
    }
    out.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn merge_symbol_candidate(
    candidates: &mut BTreeMap<String, SymbolCandidate>,
    symbol: SymbolLookup,
    signals: SymbolMatchSignals,
) {
    candidates
        .entry(symbol.id.clone())
        .and_modify(|existing| existing.signals.merge(signals))
        .or_insert(SymbolCandidate {
            symbol,
            signals,
            rank: 0,
        });
}

pub(in crate::store::redb::graph_store) fn symbol_query_tokens(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for component in split_symbol_components(query) {
        let token = component.to_ascii_lowercase();
        if !token.is_empty() && !tokens.contains(&token) {
            tokens.push(token);
        }
    }
    tokens
}

pub(in crate::store::redb::graph_store) fn push_unique_string(
    values: &mut Vec<String>,
    value: String,
) {
    if !value.is_empty() && !values.contains(&value) {
        values.push(value);
    }
}
