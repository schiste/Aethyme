//! Children, parents, docs and configs.

use super::*;

pub(in crate::store::redb::graph_store) fn prefix_end(prefix: &str) -> String {
    format!("{prefix}\u{10ffff}")
}

pub(in crate::store::redb::graph_store) fn ids_under_path_from<D: ReadableDatabase>(
    db: &D,
    table: MultimapTableDefinition<&str, &str>,
    prefix: &str,
) -> Result<Vec<String>, GraphStoreError> {
    ids_under_path_limited_from(db, table, prefix, usize::MAX)
}

pub(in crate::store::redb::graph_store) fn ids_under_path_limited_from<D: ReadableDatabase>(
    db: &D,
    table: MultimapTableDefinition<&str, &str>,
    prefix: &str,
    limit: usize,
) -> Result<Vec<String>, GraphStoreError> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let txn = db.begin_read()?;
    let t = txn.open_multimap_table(table)?;
    let end = prefix_end(prefix);
    let mut ids = BTreeSet::new();
    for entry in t.range(prefix..end.as_str())? {
        let (key, values) = entry?;
        if !key.value().starts_with(prefix) {
            continue;
        }
        for value in values {
            ids.insert(value?.value().to_string());
            if ids.len() >= limit {
                return Ok(ids.into_iter().collect());
            }
        }
    }
    Ok(ids.into_iter().collect())
}

pub(in crate::store::redb::graph_store) fn sort_nodes(nodes: &mut [StoredNode]) {
    nodes.sort_by(|left, right| {
        left.path()
            .unwrap_or("")
            .cmp(right.path().unwrap_or(""))
            .then_with(|| left.kind().cmp(&right.kind()))
            .then_with(|| left.id().cmp(right.id()))
    });
}
