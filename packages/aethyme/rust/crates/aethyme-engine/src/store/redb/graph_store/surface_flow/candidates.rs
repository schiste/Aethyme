//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn merge_surface_flow_candidate(
    candidates: &mut BTreeMap<String, SurfaceFlowCandidate>,
    node: NodeDisplay,
    token: &str,
    signals: SymbolMatchSignals,
    relation_kind: Option<EdgeKind>,
    rank: i32,
) {
    candidates
        .entry(node.id.clone())
        .and_modify(|existing| {
            existing.signals.merge(signals);
            if !existing.matched_tokens.iter().any(|value| value == token) {
                existing.matched_tokens.push(token.to_string());
                existing.matched_tokens.sort();
            }
            if let Some(kind) = relation_kind.clone() {
                push_unique_edge_kind(&mut existing.relation_kinds, kind);
            }
            existing.rank = existing.rank.max(rank);
        })
        .or_insert_with(|| {
            let mut relation_kinds = Vec::new();
            if let Some(kind) = relation_kind {
                push_unique_edge_kind(&mut relation_kinds, kind);
            }
            SurfaceFlowCandidate {
                node,
                signals,
                matched_tokens: vec![token.to_string()],
                relation_kinds,
                rank,
            }
        });
}

pub(in crate::store::redb::graph_store) fn node_display_from_symbol(
    symbol: &SymbolLookup,
) -> NodeDisplay {
    NodeDisplay {
        id: symbol.id.clone(),
        kind: symbol.kind,
        display: format!("{}::{}", symbol.path, symbol.name),
        name: symbol.name.clone(),
        path: Some(symbol.path.clone()),
        language: Some(symbol.language.clone()),
        area_id: symbol.area_id.clone(),
    }
}

pub(in crate::store::redb::graph_store) fn surface_flow_candidates_from<D, S, F, G>(
    db: &D,
    tokens: &[S],
    allowed_kind: F,
    relation_kinds: &[EdgeKind],
    generic_term: G,
    limit: usize,
) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError>
where
    D: ReadableDatabase,
    S: AsRef<str>,
    F: Fn(StoredNodeKind) -> bool,
    G: Fn(&str) -> bool,
{
    if limit == 0 {
        return Ok(Vec::new());
    }
    let terms = bounded_query_terms(tokens);
    if terms.is_empty() {
        return Ok(Vec::new());
    }

    let mut candidates = BTreeMap::new();
    for term in &terms {
        for symbol in symbols_matching_from(
            db,
            term,
            SymbolMatchOptions {
                limit: FLOW_QUERY_LIMIT,
                ..SymbolMatchOptions::default()
            },
        )? {
            if !allowed_kind(symbol.symbol.kind) {
                continue;
            }
            merge_surface_flow_candidate(
                &mut candidates,
                node_display_from_symbol(&symbol.symbol),
                term,
                symbol.signals,
                None,
                symbol.rank,
            );
        }
    }

    let txn = db.begin_read()?;
    for kind in relation_kinds {
        for edge in edges_by_kind_limited_from(db, kind.clone(), FLOW_EDGE_LOOKUP_LIMIT)? {
            for endpoint in [edge.from.as_str(), edge.to.as_str()] {
                let Some(node) = display_from_id_in_txn(&txn, endpoint)? else {
                    continue;
                };
                if !allowed_kind(node.kind) {
                    continue;
                }
                let Some(term) = terms
                    .iter()
                    .find(|term| generic_term(term) || node_text_matches_term(&node, term))
                else {
                    continue;
                };
                merge_surface_flow_candidate(
                    &mut candidates,
                    node,
                    term,
                    SymbolMatchSignals {
                        path: true,
                        ..SymbolMatchSignals::default()
                    },
                    Some(kind.clone()),
                    80,
                );
            }
        }
    }
    drop(txn);

    let relation_family = surface_flow_edge_kinds();
    for candidate in candidates.values_mut() {
        for kind in relation_kinds_for_node_from(db, &candidate.node.id, &relation_family)? {
            push_unique_edge_kind(&mut candidate.relation_kinds, kind);
        }
        candidate.rank += candidate.matched_tokens.len() as i32 * 25;
        candidate.rank += candidate.relation_kinds.len() as i32 * 20;
        if is_surface_stored_kind(candidate.node.kind) {
            candidate.rank += 15;
        }
    }

    let mut out = candidates.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        right
            .rank
            .cmp(&left.rank)
            .then_with(|| right.matched_tokens.len().cmp(&left.matched_tokens.len()))
            .then_with(|| right.relation_kinds.len().cmp(&left.relation_kinds.len()))
            .then_with(|| left.node.display.cmp(&right.node.display))
            .then_with(|| left.node.kind.cmp(&right.node.kind))
            .then_with(|| left.node.id.cmp(&right.node.id))
    });
    out.truncate(limit);
    Ok(out)
}
