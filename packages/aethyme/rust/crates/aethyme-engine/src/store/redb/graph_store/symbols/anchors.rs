//! Task anchor and usage-boundary candidates.

use super::*;

pub(in crate::store::redb::graph_store) fn merge_task_anchor_candidate(
    candidates: &mut BTreeMap<String, TaskAnchorCandidate>,
    node: NodeDisplay,
    token: &str,
    signals: SymbolMatchSignals,
) {
    candidates
        .entry(node.id.clone())
        .and_modify(|existing| {
            existing.signals.merge(signals);
            if !existing.matched_tokens.iter().any(|value| value == token) {
                existing.matched_tokens.push(token.to_string());
                existing.matched_tokens.sort();
            }
        })
        .or_insert_with(|| TaskAnchorCandidate {
            node,
            signals,
            matched_tokens: vec![token.to_string()],
        });
}

pub(in crate::store::redb::graph_store) fn task_anchor_candidates_from<
    D: ReadableDatabase,
    S: AsRef<str>,
>(
    db: &D,
    task_tokens: &[S],
    limit: usize,
) -> Result<Vec<TaskAnchorCandidate>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut candidates = BTreeMap::new();
    for token in task_tokens {
        let token = token.as_ref().trim();
        if token.len() < 2 {
            continue;
        }
        for symbol in symbols_matching_from(
            db,
            token,
            SymbolMatchOptions {
                limit,
                ..SymbolMatchOptions::default()
            },
        )? {
            let node = NodeDisplay {
                id: symbol.symbol.id.clone(),
                kind: symbol.symbol.kind,
                display: format!("{}::{}", symbol.symbol.path, symbol.symbol.name),
                name: symbol.symbol.name,
                path: Some(symbol.symbol.path),
                language: Some(symbol.symbol.language),
                area_id: symbol.symbol.area_id,
            };
            merge_task_anchor_candidate(&mut candidates, node, token, symbol.signals);
        }

        let path_ids = ids_under_path_limited_from(db, NODES_BY_PATH, token, limit)?;
        let txn = db.begin_read()?;
        for id in path_ids {
            let Some(node) = display_from_id_in_txn(&txn, &id)? else {
                continue;
            };
            merge_task_anchor_candidate(
                &mut candidates,
                node,
                token,
                SymbolMatchSignals {
                    path: true,
                    ..SymbolMatchSignals::default()
                },
            );
        }

        for area in list_areas_from(db, None)? {
            if area.name.eq_ignore_ascii_case(token)
                || area.path_prefix.eq_ignore_ascii_case(token)
                || area.path_prefix.starts_with(token)
            {
                merge_task_anchor_candidate(
                    &mut candidates,
                    NodeDisplay {
                        id: area.id.clone(),
                        kind: StoredNodeKind::Area,
                        display: area.path_prefix.clone(),
                        name: area.name.clone(),
                        path: Some(area.path_prefix.clone()),
                        language: None,
                        area_id: Some(area.id),
                    },
                    token,
                    SymbolMatchSignals {
                        area: true,
                        ..SymbolMatchSignals::default()
                    },
                );
            }
        }
    }

    let mut out = candidates.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        right
            .matched_tokens
            .len()
            .cmp(&left.matched_tokens.len())
            .then_with(|| {
                right
                    .signals
                    .signal_count()
                    .cmp(&left.signals.signal_count())
            })
            .then_with(|| left.node.display.cmp(&right.node.display))
            .then_with(|| left.node.id.cmp(&right.node.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn usage_boundary_candidates_from<D: ReadableDatabase>(
    db: &D,
    scope: &str,
    symbol_kind: Option<StoredNodeKind>,
    limit: usize,
) -> Result<Vec<UsageBoundaryCandidate>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let ids = ids_under_path_limited_from(db, NODES_BY_PATH, scope, limit.saturating_mul(4))?;
    let txn = db.begin_read()?;
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for id in ids {
        let Some(node) = get_node_in_txn(&txn, &id)? else {
            continue;
        };
        let kind = node.kind();
        let include = match symbol_kind {
            Some(expected) => kind == expected,
            None => {
                matches!(
                    kind,
                    StoredNodeKind::Function | StoredNodeKind::Class | StoredNodeKind::File
                ) || is_surface_stored_kind(kind)
            }
        };
        if !include {
            continue;
        }
        let symbol = symbol_lookup_from_node(node.clone());
        let display = node_display_from_node(node);
        if seen.insert(display.id.clone()) {
            out.push(UsageBoundaryCandidate {
                node: display,
                symbol,
            });
        }
        if out.len() >= limit {
            break;
        }
    }
    out.sort_by(|left, right| {
        left.node
            .path
            .cmp(&right.node.path)
            .then_with(|| left.node.kind.cmp(&right.node.kind))
            .then_with(|| left.node.display.cmp(&right.node.display))
            .then_with(|| left.node.id.cmp(&right.node.id))
    });
    Ok(out)
}
