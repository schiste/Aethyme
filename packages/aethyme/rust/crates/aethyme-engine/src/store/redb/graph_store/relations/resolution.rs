//! Children, parents, docs and configs.

use super::*;

pub(super) fn exact_path_ids_from<D: ReadableDatabase>(
    db: &D,
    definition: MultimapTableDefinition<&str, &str>,
    path: &str,
    limit: usize,
) -> Result<BoundedNodeIds, GraphStoreError> {
    let txn = db.begin_read()?;
    let table = txn.open_multimap_table(definition)?;
    let mut ids = Vec::new();
    for row in table.get(path)? {
        if ids.len() == limit {
            return Ok(BoundedFunctionIds {
                ids,
                truncated: true,
            });
        }
        ids.push(row?.value().to_string());
    }
    Ok(BoundedFunctionIds {
        ids,
        truncated: false,
    })
}

pub(in crate::store::redb::graph_store) fn resolve_file_path_from<D: ReadableDatabase>(
    db: &D,
    path: &str,
) -> Result<Option<FileNode>, GraphStoreError> {
    let ids = {
        let txn = db.begin_read()?;
        let t = txn.open_multimap_table(NODES_BY_PATH)?;
        let mut ids = Vec::new();
        for row in t.get(path)? {
            ids.push(row?.value().to_string());
        }
        ids
    };
    let txn = db.begin_read()?;
    for id in ids {
        if let Some(file) = read_table_node::<FileNode>(&txn, FILES, &id)? {
            return Ok(Some(file));
        }
    }
    Ok(None)
}
