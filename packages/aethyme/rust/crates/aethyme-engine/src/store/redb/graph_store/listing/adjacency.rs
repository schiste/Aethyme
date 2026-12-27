//! Listing the repository, directories and unresolved symbols.

use super::*;

pub(in crate::store::redb::graph_store) fn collect_adjacency<D: ReadableDatabase>(
    db: &D,
    table: MultimapTableDefinition<&str, &[u8]>,
    key: &str,
) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = match txn.open_multimap_table(table) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for r in t.get(key)? {
        let row = r?;
        let rec: AdjacencyRecord = bincode::deserialize(row.value())?;
        out.push(rec);
    }
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn collect_adjacency_limited<D: ReadableDatabase>(
    db: &D,
    table: MultimapTableDefinition<&str, &[u8]>,
    key: &str,
    max_raw_rows: usize,
) -> Result<(Vec<AdjacencyRecord>, usize, bool), GraphStoreError> {
    let txn = db.begin_read()?;
    let t = match txn.open_multimap_table(table) {
        Ok(t) => t,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok((Vec::new(), 0, false)),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    let mut raw_rows_scanned = 0;
    for row in t.get(key)?.take(max_raw_rows) {
        let row = row?;
        raw_rows_scanned += 1;
        out.push(bincode::deserialize(row.value())?);
    }
    // Do not use a lookahead row to refine this result: exactly exhausting
    // the budget is conservatively incomplete, even if the table ended there.
    let truncated = max_raw_rows == 0 || raw_rows_scanned == max_raw_rows;
    Ok((out, raw_rows_scanned, truncated))
}

pub(in crate::store::redb::graph_store) fn edge_count_from<D: ReadableDatabase>(
    db: &D,
) -> Result<u64, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(EDGES_OUT)?;
    let mut count = 0;
    for entry in t.iter()? {
        let (_, values) = entry?;
        for value in values {
            value?;
            count += 1;
        }
    }
    Ok(count)
}

pub(in crate::store::redb::graph_store) fn all_edges_from<D: ReadableDatabase>(
    db: &D,
) -> Result<Vec<Edge>, GraphStoreError> {
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(EDGES_OUT)?;
    let mut edges = Vec::new();
    for entry in t.iter()? {
        let (key, values) = entry?;
        let from = key.value().to_string();
        for value in values {
            let row = value?;
            let rec: AdjacencyRecord = bincode::deserialize(row.value())?;
            edges.push(Edge::new(
                from.clone(),
                rec.other.as_str(),
                rec.kind,
                rec.confidence,
                rec.source.as_str(),
            ));
        }
    }
    edges.sort();
    Ok(edges)
}
