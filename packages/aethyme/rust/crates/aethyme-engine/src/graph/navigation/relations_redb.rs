//! Symbols in the scope of a change.

use super::*;

pub(super) fn relation_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
    relation: RedbGraphRelation,
    relation_name: &str,
) -> Result<GraphRelationView, GraphStoreError> {
    let Some(id) = resolved_redb_target_id(store, target)? else {
        return Ok(GraphRelationView {
            target: target.to_string(),
            relation: relation_name.to_string(),
            items: Vec::new(),
        });
    };

    let view = store.relation_view(&id, relation)?;
    let mut items = view
        .items
        .into_iter()
        .map(redb_relation_item)
        .collect::<Vec<_>>();
    items.sort();
    items.dedup();
    Ok(GraphRelationView {
        target: target.to_string(),
        relation: relation_name.to_string(),
        items,
    })
}

fn redb_relation_item(item: RedbRelationItem) -> GraphRelationItem {
    let display = item.node.path.clone().unwrap_or(item.node.display);
    GraphRelationItem {
        id: item.node.id,
        kind: redb_kind_label(item.node.kind).to_string(),
        display,
        relation: item.relation,
        confidence: item.confidence,
    }
}

pub(super) fn resolved_redb_target_id(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<Option<String>, GraphStoreError> {
    let target = target.trim();
    if target.is_empty() {
        return Ok(None);
    }

    if store.node_display(target)?.is_some() {
        return Ok(Some(target.to_string()));
    }

    if let Some(file) = store.resolve_file_path(target)? {
        return Ok(Some(file.id));
    }

    for area in store.list_areas(None)? {
        if area.id == target
            || area.name.eq_ignore_ascii_case(target)
            || area.path_prefix.eq_ignore_ascii_case(target)
        {
            return Ok(Some(area.id));
        }
    }

    for node in store.nodes_under_path(target)? {
        if node.id() == target
            || node
                .path()
                .map(|path| path.eq_ignore_ascii_case(target))
                .unwrap_or(false)
        {
            return Ok(Some(node.id().to_string()));
        }
    }

    if let Some((path, name)) = target.rsplit_once("::") {
        for symbol in store.find_symbols(name, None)? {
            if symbol.path.eq_ignore_ascii_case(path)
                || format!("{}::{}", symbol.path, symbol.name).eq_ignore_ascii_case(target)
            {
                return Ok(Some(symbol.id));
            }
        }
    }

    if let Some(symbol) = store.find_symbols(target, None)?.into_iter().next() {
        return Ok(Some(symbol.id));
    }

    Ok(None)
}

pub(super) fn relation_item_for_display_redb(
    store: &ReadOnlyGraphStore,
    display: &str,
    relation: &str,
) -> Result<Option<GraphRelationItem>, GraphStoreError> {
    let Some(target_id) = resolved_redb_target_id(store, display)? else {
        return Ok(None);
    };
    let Some(node) = store.node_display(&target_id)? else {
        return Ok(None);
    };
    Ok(Some(GraphRelationItem {
        id: node.id,
        kind: redb_kind_label(node.kind).to_string(),
        display: node.path.unwrap_or(node.display),
        relation: relation.to_string(),
        confidence: 1000,
    }))
}
