//! Symbols in the scope of a change.

use super::*;

pub(super) fn change_task_next_items(
    map: &RepositoryMap,
    anchors: &[Anchor],
) -> Vec<GraphRelationItem> {
    let mut items = Vec::new();
    for display in change_task_anchor_displays(anchors) {
        if let Some(item) = relation_item_for_display(map, &display, "next") {
            items.push(item);
        }
    }
    if let Some(primary) = anchors.first() {
        let primary_target = match primary.kind {
            AnchorKind::Symbol => primary.id.as_str(),
            _ => primary.file.as_deref().unwrap_or(&primary.id),
        };
        for relation in [
            callers_view(map, primary_target),
            callees_view(map, primary_target),
            docs_view(map, primary_target),
            configs_view(map, primary_target),
        ] {
            for item in relation.items.into_iter().take(2) {
                let adjusted_item = if item.kind == "function" {
                    if let Some(function) =
                        map.functions.iter().find(|function| function.id == item.id)
                    {
                        relation_item_for_display(map, &function.file_path, "next").unwrap_or(item)
                    } else {
                        item
                    }
                } else {
                    item
                };
                if !items.iter().any(|existing| existing.id == adjusted_item.id) {
                    items.push(adjusted_item);
                }
            }
        }
    }
    items
}

pub(super) fn change_task_next_items_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
) -> Result<Vec<GraphRelationItem>, GraphStoreError> {
    let mut items = Vec::new();
    for display in change_task_anchor_displays(anchors) {
        if let Some(item) = relation_item_for_display_redb(store, &display, "next")? {
            items.push(item);
        }
    }
    if let Some(primary) = anchors.first() {
        let primary_target = match primary.kind {
            AnchorKind::Symbol => primary.id.as_str(),
            _ => primary.file.as_deref().unwrap_or(&primary.id),
        };
        for relation in [
            callers_view_redb(store, primary_target)?,
            callees_view_redb(store, primary_target)?,
            docs_view_redb(store, primary_target)?,
            configs_view_redb(store, primary_target)?,
        ] {
            for item in relation.items.into_iter().take(2) {
                let adjusted_item = if item.kind == "function" {
                    relation_item_for_display_redb(store, &item.display, "next")?.unwrap_or(item)
                } else {
                    item
                };
                if !items.iter().any(|existing| existing.id == adjusted_item.id) {
                    items.push(adjusted_item);
                }
            }
        }
    }
    Ok(items)
}
