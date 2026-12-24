//! Children, parents, docs and configs.

use super::*;

pub(in crate::store::redb::graph_store) fn neighbors_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    direction: NeighborDirection,
    kind: Option<EdgeKind>,
) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
    let table = match direction {
        NeighborDirection::Outgoing => EDGES_OUT,
        NeighborDirection::Incoming => EDGES_IN,
    };
    let mut rows = collect_adjacency(db, table, id)?;
    if let Some(expected) = kind {
        rows.retain(|row| row.kind == expected);
    }
    rows.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.other.cmp(&right.other))
            .then_with(|| left.source.cmp(&right.source))
    });
    Ok(rows)
}

pub(in crate::store::redb::graph_store) fn neighbors_limited_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    direction: NeighborDirection,
    kind: Option<EdgeKind>,
    max_raw_rows: usize,
) -> Result<BoundedAdjacency, GraphStoreError> {
    let table = match direction {
        NeighborDirection::Outgoing => EDGES_OUT,
        NeighborDirection::Incoming => EDGES_IN,
    };
    let (mut rows, raw_rows_scanned, truncated) =
        collect_adjacency_limited(db, table, id, max_raw_rows)?;
    if let Some(expected) = kind {
        rows.retain(|row| row.kind == expected);
    }
    rows.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.other.cmp(&right.other))
            .then_with(|| left.source.cmp(&right.source))
    });
    Ok(BoundedAdjacency {
        records: rows,
        raw_rows_scanned,
        truncated,
    })
}

pub(in crate::store::redb::graph_store) fn edges_by_kind_limited_from<D: ReadableDatabase>(
    db: &D,
    kind: EdgeKind,
    limit: usize,
) -> Result<Vec<Edge>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(EDGES_BY_KIND)?;
    let mut edges = Vec::new();
    for row in t.get(edge_kind_label(&kind))? {
        let edge: Edge = bincode::deserialize(row?.value())?;
        edges.push(edge);
        if edges.len() >= limit {
            break;
        }
    }
    edges.sort();
    edges.dedup();
    edges.truncate(limit);
    Ok(edges)
}
