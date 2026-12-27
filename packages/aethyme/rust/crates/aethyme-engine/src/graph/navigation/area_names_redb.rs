//! Symbols in the scope of a change.

use super::*;

pub(super) fn redb_area_display_name(
    store: &ReadOnlyGraphStore,
    id_or_name: &str,
) -> Result<Option<String>, GraphStoreError> {
    for area in store.list_areas(None)? {
        if area.id == id_or_name || area.name == id_or_name {
            return Ok(Some(area.name));
        }
    }
    Ok(None)
}

pub(super) fn redb_area_name_by_id(
    store: &ReadOnlyGraphStore,
    area_id: &str,
) -> Result<Option<String>, GraphStoreError> {
    Ok(store.node_display(area_id)?.map(|node| node.name))
}

pub(super) fn file_area_name_redb_nav(
    store: &ReadOnlyGraphStore,
    file_path: &str,
) -> Result<Option<String>, GraphStoreError> {
    let Some(area_id) = store.area_for_node(file_path)? else {
        return Ok(None);
    };
    redb_area_name_by_id(store, &area_id)
}

pub(crate) fn file_for_redb_symbol(
    store: &ReadOnlyGraphStore,
    symbol_id: &str,
) -> Result<Option<String>, GraphStoreError> {
    Ok(store.node_display(symbol_id)?.and_then(|node| {
        if matches!(node.kind, StoredNodeKind::Function | StoredNodeKind::Class) {
            node.path
        } else {
            None
        }
    }))
}
