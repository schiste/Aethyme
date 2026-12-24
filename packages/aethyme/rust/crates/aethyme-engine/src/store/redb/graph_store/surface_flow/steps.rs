//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn resolve_query_nodes_from<D: ReadableDatabase>(
    db: &D,
    query: &str,
    limit: usize,
) -> Result<Vec<NodeDisplay>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = BTreeMap::new();
    if let Some(node) = node_display_from(db, trimmed)? {
        out.insert(node.id.clone(), node);
    }
    if let Some(file) = resolve_file_path_from(db, trimmed)? {
        let node = node_display_from_node(StoredNode::File(file));
        out.insert(node.id.clone(), node);
    }
    for symbol in symbols_matching_from(
        db,
        trimmed,
        SymbolMatchOptions {
            limit,
            ..SymbolMatchOptions::default()
        },
    )? {
        let node = node_display_from_symbol(&symbol.symbol);
        out.insert(node.id.clone(), node);
        if out.len() >= limit {
            break;
        }
    }
    if trimmed.contains('/') {
        let ids = ids_under_path_limited_from(db, NODES_BY_PATH, trimmed, limit)?;
        let txn = db.begin_read()?;
        for id in ids {
            if let Some(node) = display_from_id_in_txn(&txn, &id)? {
                out.insert(node.id.clone(), node);
                if out.len() >= limit {
                    break;
                }
            }
        }
    }
    let mut nodes = out.into_values().collect::<Vec<_>>();
    nodes.sort_by(|left, right| {
        left.display
            .cmp(&right.display)
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.id.cmp(&right.id))
    });
    nodes.truncate(limit);
    Ok(nodes)
}

pub(in crate::store::redb::graph_store) fn relation_steps_for_node_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    directions: &[NeighborDirection],
    kinds: &[EdgeKind],
    limit: usize,
) -> Result<Vec<FlowRelationStep>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut steps = BTreeMap::new();
    for direction in directions {
        for edge in neighbors_from(db, id, *direction, None)? {
            if !kinds.contains(&edge.kind) {
                continue;
            }
            let (from_id, to_id) = match direction {
                NeighborDirection::Outgoing => (id, edge.other.as_str()),
                NeighborDirection::Incoming => (edge.other.as_str(), id),
            };
            let Some(from) = node_display_from(db, from_id)? else {
                continue;
            };
            let Some(to) = node_display_from(db, to_id)? else {
                continue;
            };
            steps.insert(
                (from.id.clone(), to.id.clone(), edge.kind.clone()),
                FlowRelationStep {
                    from,
                    to,
                    edge_kind: edge.kind,
                    confidence: edge.confidence,
                    source: edge.source.to_string(),
                },
            );
            if steps.len() >= limit {
                break;
            }
        }
        if steps.len() >= limit {
            break;
        }
    }
    let mut out = steps.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        left.edge_kind
            .cmp(&right.edge_kind)
            .then_with(|| left.from.display.cmp(&right.from.display))
            .then_with(|| left.to.display.cmp(&right.to.display))
            .then_with(|| left.from.id.cmp(&right.from.id))
            .then_with(|| left.to.id.cmp(&right.to.id))
    });
    out.truncate(limit);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn insert_chain_step(
    steps: &mut BTreeMap<(String, String, EdgeKind), FlowRelationStep>,
    step: FlowRelationStep,
) {
    steps
        .entry((
            step.from.id.clone(),
            step.to.id.clone(),
            step.edge_kind.clone(),
        ))
        .or_insert(step);
}
