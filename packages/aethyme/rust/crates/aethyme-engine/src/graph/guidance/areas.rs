//! The primary areas of a task.

use super::*;

pub(super) fn primary_area_names(map: &RepositoryMap, anchors: &[Anchor]) -> Vec<String> {
    let folder_areas = anchors
        .iter()
        .filter_map(|anchor| match anchor.kind {
            AnchorKind::Folder => map
                .areas
                .iter()
                .find(|area| area.id == anchor.id || area.name == anchor.id)
                .map(|area| area.name.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if !folder_areas.is_empty() {
        let mut unique = Vec::new();
        for area in folder_areas {
            if !unique.contains(&area) {
                unique.push(area);
            }
        }
        return unique;
    }

    let mut areas = Vec::new();
    for anchor in anchors {
        match anchor.kind {
            AnchorKind::Folder => {}
            AnchorKind::File => {
                if let Some(area) =
                    file_area_name(map, anchor.file.as_deref().unwrap_or(&anchor.id))
                    && !areas.contains(&area)
                {
                    areas.push(area);
                }
            }
            AnchorKind::Symbol => {
                if let Some(file) = anchor
                    .file
                    .as_deref()
                    .or_else(|| file_for_symbol(map, &anchor.id))
                    && let Some(area) = file_area_name(map, file)
                    && !areas.contains(&area)
                {
                    areas.push(area);
                }
            }
        }
    }
    areas
}

pub(super) fn file_in_primary_areas(
    map: &RepositoryMap,
    file_path: &str,
    primary_areas: &BTreeSet<String>,
) -> bool {
    file_area_name(map, file_path).is_some_and(|area| primary_areas.contains(&area))
}

fn file_area_name(map: &RepositoryMap, file_path: &str) -> Option<String> {
    map.files
        .iter()
        .find(|file| file.path == file_path)
        .and_then(|file| file.area_id.as_deref())
        .and_then(|area_id| area_name(map, area_id))
}

pub(super) fn area_name(map: &RepositoryMap, area_id: &str) -> Option<String> {
    map.areas
        .iter()
        .find(|area| area.id == area_id)
        .map(|area| area.name.clone())
}
