//! Direct callers and importers.

use super::*;

pub(super) fn callable_callers(
    store: &ReadOnlyGraphStore,
    node_id: &str,
    remaining_raw_rows: &mut usize,
    truncated: &mut bool,
) -> Result<Vec<(String, String)>, GraphStoreError> {
    let mut adjacency = bounded_neighbors(
        store,
        node_id,
        NeighborDirection::Incoming,
        EdgeKind::Calls,
        remaining_raw_rows,
        truncated,
    )?;
    adjacency.sort_by(|left, right| {
        left.other
            .as_str()
            .cmp(right.other.as_str())
            .then_with(|| left.source.as_str().cmp(right.source.as_str()))
            .then_with(|| left.confidence.cmp(&right.confidence))
    });

    let mut callers = Vec::new();
    for edge in adjacency {
        let caller_id = edge.other.as_str();
        let Some(display) = store.node_display(caller_id)? else {
            continue;
        };
        if display.kind != StoredNodeKind::Function {
            continue;
        }
        let Some(path) = display.path else {
            continue;
        };
        callers.push((caller_id.to_string(), path));
    }
    callers.dedup();
    Ok(callers)
}

pub(super) fn file_importers(
    store: &ReadOnlyGraphStore,
    node_id: &str,
    remaining_raw_rows: &mut usize,
    truncated: &mut bool,
) -> Result<Vec<(String, String)>, GraphStoreError> {
    let mut adjacency = bounded_neighbors(
        store,
        node_id,
        NeighborDirection::Incoming,
        EdgeKind::Imports,
        remaining_raw_rows,
        truncated,
    )?;
    adjacency.sort_by(|left, right| {
        left.other
            .as_str()
            .cmp(right.other.as_str())
            .then_with(|| left.source.as_str().cmp(right.source.as_str()))
            .then_with(|| left.confidence.cmp(&right.confidence))
    });

    let mut importers = Vec::new();
    for edge in adjacency {
        let importer_id = edge.other.as_str();
        let Some(display) = store.node_display(importer_id)? else {
            *truncated = true;
            continue;
        };
        if display.kind != StoredNodeKind::File {
            *truncated = true;
            continue;
        }
        let Some(path) = display.path.filter(|path| is_safe_repo_relative(path)) else {
            *truncated = true;
            continue;
        };
        importers.push((importer_id.to_string(), path));
    }
    importers.dedup();
    Ok(importers)
}

pub(super) fn bounded_neighbors(
    store: &ReadOnlyGraphStore,
    node_id: &str,
    direction: NeighborDirection,
    kind: EdgeKind,
    remaining_raw_rows: &mut usize,
    truncated: &mut bool,
) -> Result<Vec<aethyme_engine::store::redb::graph_store::AdjacencyRecord>, GraphStoreError> {
    let bounded = store.neighbors_limited(node_id, direction, Some(kind), *remaining_raw_rows)?;
    *remaining_raw_rows = remaining_raw_rows.saturating_sub(bounded.raw_rows_scanned);
    *truncated |= bounded.truncated;
    Ok(bounded.records)
}
