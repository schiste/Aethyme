//! What a node is shown as.

use super::*;

pub(in crate::store::redb::graph_store) fn node_display_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
) -> Result<Option<NodeDisplay>, GraphStoreError> {
    let txn = db.begin_read()?;
    display_from_id_in_txn(&txn, id)
}

pub(in crate::store::redb::graph_store) fn area_id_from_node(node: &StoredNode) -> Option<String> {
    match node {
        StoredNode::Repository(_) => None,
        StoredNode::Directory(node) => node.area_id.clone(),
        StoredNode::File(node) => node.area_id.clone(),
        StoredNode::Area(node) => Some(node.id.clone()),
        StoredNode::Function(node) => node.area_id.as_ref().map(|id| id.to_string()),
        StoredNode::Class(node) => node.area_id.as_ref().map(|id| id.to_string()),
        StoredNode::Doc(node) => node.area_id.clone(),
        StoredNode::Config(node) => node.area_id.clone(),
        StoredNode::Surface(node) => node.area_id.as_ref().map(|id| id.to_string()),
        StoredNode::Unresolved(node) => node.area_id.as_ref().map(|id| id.to_string()),
    }
}

pub(in crate::store::redb::graph_store) fn path_from_node(node: &StoredNode) -> Option<String> {
    node.path().map(str::to_string)
}

pub(in crate::store::redb::graph_store) fn area_for_node_from<D: ReadableDatabase>(
    db: &D,
    id_or_path: &str,
) -> Result<Option<String>, GraphStoreError> {
    let txn = db.begin_read()?;
    if let Some(node) = get_node_in_txn(&txn, id_or_path)? {
        return Ok(area_id_from_node(&node));
    }
    drop(txn);
    Ok(resolve_file_path_from(db, id_or_path)?.and_then(|file| file.area_id))
}
