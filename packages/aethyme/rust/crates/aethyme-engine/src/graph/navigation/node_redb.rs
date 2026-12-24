//! Symbols in the scope of a change.

use super::*;

pub fn node_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<Option<GraphNodeView>, GraphStoreError> {
    let Some(id) = resolved_redb_target_id(store, target)? else {
        return Ok(None);
    };
    let Some(node) = store.node_display(&id)? else {
        return Ok(None);
    };
    Ok(Some(redb_node_view(store, node)?))
}

fn redb_node_view(
    store: &ReadOnlyGraphStore,
    node: NodeDisplay,
) -> Result<GraphNodeView, GraphStoreError> {
    let area = redb_area_name(store, &node)?;
    let (source, confidence) = redb_node_source_confidence(node.kind);
    let annotations = redb_annotations(store, &node)?;
    Ok(GraphNodeView {
        id: node.id,
        kind: redb_kind_label(node.kind).to_string(),
        label: node.name,
        path: node.path,
        language: node.language,
        source: source.to_string(),
        confidence,
        area,
        annotations,
    })
}
