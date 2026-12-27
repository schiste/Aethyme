//! Symbols in the scope of a change.

use super::*;

pub(super) fn direct_change_relations(map: &RepositoryMap, target: &str) -> [GraphRelationView; 4] {
    [
        callers_view(map, target),
        callees_view(map, target),
        docs_view(map, target),
        configs_view(map, target),
    ]
}

pub(super) fn direct_change_relations_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<[GraphRelationView; 4], GraphStoreError> {
    Ok([
        callers_view_redb(store, target)?,
        callees_view_redb(store, target)?,
        docs_view_redb(store, target)?,
        configs_view_redb(store, target)?,
    ])
}

pub(super) fn change_display_for_relation_item(
    map: &RepositoryMap,
    item: GraphRelationItem,
) -> String {
    if item.kind == "function"
        && let Some(function) = map.functions.iter().find(|function| function.id == item.id)
    {
        return function.file_path.to_string();
    }
    item.display
}

pub(super) fn change_display_for_redb_relation_item(
    store: &ReadOnlyGraphStore,
    item: GraphRelationItem,
) -> Result<String, GraphStoreError> {
    if item.kind == "function"
        && let Some(node) = store.node_display(&item.id)?
        && let Some(path) = node.path
    {
        return Ok(path);
    }
    Ok(item.display)
}
