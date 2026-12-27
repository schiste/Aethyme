//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn file_for_symbol_redb(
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

pub(super) fn file_area_name_redb(
    store: &ReadOnlyGraphStore,
    file_path: &str,
) -> Result<Option<String>, GraphStoreError> {
    let Some(area_id) = store.area_for_node(file_path)? else {
        return Ok(None);
    };
    Ok(store.node_display(&area_id)?.map(|area| area.name))
}

pub(super) fn area_anchors_redb(
    overview: &OverviewV2,
    queries: &[String],
    wants_area: bool,
    limit: usize,
) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    for area in &overview.areas {
        let area_lower = area.name.to_ascii_lowercase();
        let matching_queries = queries
            .iter()
            .filter(|query| area_lower.contains(query.as_str()))
            .count() as i32;
        let mut score = matching_queries * 8;
        if wants_area && matching_queries > 0 {
            score += 4;
        }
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
