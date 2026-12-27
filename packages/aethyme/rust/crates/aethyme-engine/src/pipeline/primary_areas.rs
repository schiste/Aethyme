//! The primary areas of a pack.

use super::*;

pub(super) fn primary_area_names(map: &RepositoryMap, anchors: &[Anchor]) -> Vec<String> {
    let mut areas = anchors
        .iter()
        .filter_map(|anchor| match anchor.kind {
            AnchorKind::Folder => Some(anchor.id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();

    if areas.is_empty() {
        for anchor in anchors {
            let file_path = match anchor.kind {
                AnchorKind::File => anchor.file.as_deref().unwrap_or(&anchor.id),
                AnchorKind::Symbol => anchor.file.as_deref().unwrap_or(""),
                AnchorKind::Folder => "",
            };
            if file_path.is_empty() {
                continue;
            }
            if let Some(area) = map
                .files
                .iter()
                .find(|file| file.path == file_path)
                .and_then(|file| file.area_id.as_deref())
                .and_then(|area_id| map.areas.iter().find(|area| area.id == area_id))
                .map(|area| area.name.clone())
                && !areas.contains(&area)
            {
                areas.push(area);
            }
        }
    }

    areas
}

pub(super) fn display_in_primary_area(
    map: &RepositoryMap,
    display: &str,
    primary_areas: &[String],
) -> bool {
    if primary_areas.is_empty() {
        return true;
    }
    if primary_areas.iter().any(|area| area == display) {
        return true;
    }
    map.files
        .iter()
        .find(|file| file.path == display)
        .and_then(|file| file.area_id.as_deref())
        .and_then(|area_id| map.areas.iter().find(|area| area.id == area_id))
        .map(|area| primary_areas.contains(&area.name))
        .unwrap_or(false)
}
