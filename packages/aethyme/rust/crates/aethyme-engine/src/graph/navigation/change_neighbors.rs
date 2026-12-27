//! Symbols in the scope of a change.

use super::*;

pub(super) fn change_neighbor_displays(map: &RepositoryMap, anchor: &Anchor) -> Vec<String> {
    let target = match anchor.kind {
        AnchorKind::Symbol => anchor.id.as_str(),
        _ => anchor.file.as_deref().unwrap_or(&anchor.id),
    };
    let mut displays = Vec::new();
    for relation in direct_change_relations(map, target) {
        for item in relation.items {
            let display = change_display_for_relation_item(map, item);
            if !displays.contains(&display) {
                displays.push(display);
            }
        }
    }
    if anchor.kind == AnchorKind::File {
        let file_function_ids = map
            .functions
            .iter()
            .filter(|function| function.file_path == target)
            .map(|function| function.id.clone())
            .collect::<Vec<_>>();
        for function_id in file_function_ids {
            for relation in [
                callers_view(map, &function_id),
                callees_view(map, &function_id),
            ] {
                for item in relation.items {
                    let display = change_display_for_relation_item(map, item);
                    if !displays.contains(&display) {
                        displays.push(display);
                    }
                }
            }
        }
    }
    displays
}

pub(super) fn change_neighbor_displays_redb(
    store: &ReadOnlyGraphStore,
    anchor: &Anchor,
) -> Result<Vec<String>, GraphStoreError> {
    let target = match anchor.kind {
        AnchorKind::Symbol => anchor.id.as_str(),
        _ => anchor.file.as_deref().unwrap_or(&anchor.id),
    };
    let mut displays = Vec::new();
    for relation in direct_change_relations_redb(store, target)? {
        for item in relation.items {
            let display = change_display_for_redb_relation_item(store, item)?;
            if !displays.contains(&display) {
                displays.push(display);
            }
        }
    }
    if anchor.kind == AnchorKind::File {
        let file = anchor.file.as_deref().unwrap_or(&anchor.id);
        let file_function_ids = store
            .functions_under_path(file)?
            .into_iter()
            .filter(|function| function.file_path.as_str() == file)
            .map(|function| function.id.to_string())
            .collect::<Vec<_>>();
        for function_id in file_function_ids {
            for relation in [
                callers_view_redb(store, &function_id)?,
                callees_view_redb(store, &function_id)?,
            ] {
                for item in relation.items {
                    let display = change_display_for_redb_relation_item(store, item)?;
                    if !displays.contains(&display) {
                        displays.push(display);
                    }
                }
            }
        }
    }
    Ok(displays)
}
