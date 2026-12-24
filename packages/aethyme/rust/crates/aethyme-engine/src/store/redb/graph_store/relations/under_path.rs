//! Children, parents, docs and configs.

use super::*;

pub(in crate::store::redb::graph_store) fn nodes_under_path_from<D: ReadableDatabase>(
    db: &D,
    prefix: &str,
) -> Result<Vec<StoredNode>, GraphStoreError> {
    let ids = ids_under_path_from(db, NODES_BY_PATH, prefix)?;
    let txn = db.begin_read()?;
    let mut nodes = Vec::new();
    for id in ids {
        if let Some(node) = get_node_in_txn(&txn, &id)? {
            nodes.push(node);
        }
    }
    sort_nodes(&mut nodes);
    Ok(nodes)
}

pub(in crate::store::redb::graph_store) fn functions_under_path_from<D: ReadableDatabase>(
    db: &D,
    prefix: &str,
) -> Result<Vec<FunctionNode>, GraphStoreError> {
    let ids = ids_under_path_from(db, FUNCTIONS_BY_PATH, prefix)?;
    let txn = db.begin_read()?;
    let mut functions = Vec::new();
    for id in ids {
        if let Some(function) = read_table_node::<FunctionNode>(&txn, FUNCTIONS, &id)? {
            functions.push(function);
        }
    }
    functions.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(functions)
}

pub(in crate::store::redb::graph_store) fn function_ids_for_path_from<D: ReadableDatabase>(
    db: &D,
    path: &str,
    limit: usize,
) -> Result<BoundedFunctionIds, GraphStoreError> {
    exact_path_ids_from(db, FUNCTIONS_BY_PATH, path, limit)
}

pub(in crate::store::redb::graph_store) fn node_ids_for_path_from<D: ReadableDatabase>(
    db: &D,
    path: &str,
    limit: usize,
) -> Result<BoundedNodeIds, GraphStoreError> {
    exact_path_ids_from(db, NODES_BY_PATH, path, limit)
}
