//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn filter_primary_area_anchors(
    map: &RepositoryMap,
    anchors: Vec<Anchor>,
    limit: usize,
) -> Vec<Anchor> {
    let primary_areas = anchors
        .iter()
        .filter_map(|anchor| match anchor.kind {
            AnchorKind::Folder => Some(anchor.id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    if primary_areas.is_empty() {
        return anchors;
    }

    let mut filtered = Vec::new();
    for anchor in anchors {
        let keep = match anchor.kind {
            AnchorKind::Folder => primary_areas.contains(&anchor.id),
            AnchorKind::File | AnchorKind::Symbol => anchor
                .file
                .as_deref()
                .or_else(|| file_for_symbol(map, &anchor.id))
                .and_then(|file| file_area_name(map, file))
                .is_some_and(|area| primary_areas.contains(&area)),
        };
        if keep && !filtered.contains(&anchor) {
            filtered.push(anchor);
        }
        if filtered.len() == limit {
            break;
        }
    }
    filtered
}

pub(super) fn filter_primary_area_anchors_redb(
    store: &ReadOnlyGraphStore,
    anchors: Vec<Anchor>,
    limit: usize,
) -> Result<Vec<Anchor>, GraphStoreError> {
    let primary_areas = anchors
        .iter()
        .filter_map(|anchor| match anchor.kind {
            AnchorKind::Folder => Some(anchor.id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    if primary_areas.is_empty() {
        return Ok(anchors);
    }

    let mut filtered = Vec::new();
    for anchor in anchors {
        let keep = match anchor.kind {
            AnchorKind::Folder => primary_areas.contains(&anchor.id),
            AnchorKind::File | AnchorKind::Symbol => {
                let file = match anchor.file.clone() {
                    Some(file) => Some(file),
                    None => file_for_symbol_redb(store, &anchor.id)?,
                };
                match file {
                    Some(file) => file_area_name_redb(store, &file)?
                        .is_some_and(|area| primary_areas.contains(&area)),
                    None => false,
                }
            }
        };
        if keep && !filtered.contains(&anchor) {
            filtered.push(anchor);
        }
        if filtered.len() == limit {
            break;
        }
    }
    Ok(filtered)
}
