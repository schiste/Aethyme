//! Area and configuration anchors for explaining a repository.

use super::*;

pub(in crate::graph) fn file_for_symbol<'a>(
    map: &'a RepositoryMap,
    symbol_id: &str,
) -> Option<&'a str> {
    map.functions
        .iter()
        .find(|function| function.id == symbol_id)
        .map(|function| function.file_path.as_str())
        .or_else(|| {
            map.classes
                .iter()
                .find(|class| class.id == symbol_id)
                .map(|class| class.file_path.as_str())
        })
}

pub(super) fn file_area_name(map: &RepositoryMap, file_path: &str) -> Option<String> {
    map.files
        .iter()
        .find(|file| file.path == file_path)
        .and_then(|file| file.area_id.as_deref())
        .and_then(|area_id| map.areas.iter().find(|area| area.id == area_id))
        .map(|area| area.name.clone())
}

pub(super) fn area_anchors(
    map: &RepositoryMap,
    queries: &[String],
    wants_area: bool,
    limit: usize,
) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for area in &map.areas {
        let area_lower = area.name.to_ascii_lowercase();
        let matching_queries = queries
            .iter()
            .filter(|query| area_lower.contains(query.as_str()))
            .count() as i32;
        let mut score = matching_queries * 8;
        if wants_area && matching_queries > 0 {
            score += 4;
        }
        // Prefer exact name matches over substring-in-path matches.
        // e.g. area "packages" exactly matching query "packages" should beat
        // area "backend/controls" matching query "controls" via substring.
        let leaf_name = area_lower.rsplit('/').next().unwrap_or(&area_lower);
        if queries.iter().any(|query| leaf_name == query.as_str()) {
            score += 10;
        }
        if score == 0 {
            continue;
        }
        anchors.push((
            score,
            Anchor::new(AnchorKind::Folder, &area.name, None::<String>, "area match"),
        ));
    }
    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}
