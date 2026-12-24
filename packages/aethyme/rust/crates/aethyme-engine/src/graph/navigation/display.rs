//! Symbols in the scope of a change.

use super::*;

pub(super) fn relation_item_for_display(
    map: &RepositoryMap,
    display: &str,
    relation: &str,
) -> Option<GraphRelationItem> {
    let target_id = resolved_target_id(map, display)?;
    relation_item(map, &target_id, relation, 1000)
}

pub(super) fn relation_item_for_task_display_redb(
    store: &ReadOnlyGraphStore,
    display: &str,
    relation: &str,
) -> Result<Option<GraphRelationItem>, GraphStoreError> {
    let semantic = store.overview_v2(OverviewV2Limits {
        area_limit: 0,
        directory_limit: 0,
        entrypoint_limit: 0,
        risk_limit: 0,
        file_limit: 0,
        function_limit: 0,
        class_limit: 0,
        doc_limit: 500,
        config_limit: 500,
        surface_limit: 0,
        unresolved_limit: 0,
    })?;
    if let Some(config) = semantic
        .configs
        .into_iter()
        .find(|config| config.path == display)
    {
        return Ok(Some(GraphRelationItem {
            id: config.id,
            kind: "config".to_string(),
            display: config.path,
            relation: relation.to_string(),
            confidence: 1000,
        }));
    }
    if let Some(doc) = semantic.docs.into_iter().find(|doc| doc.path == display) {
        return Ok(Some(GraphRelationItem {
            id: doc.id,
            kind: "doc".to_string(),
            display: doc.path,
            relation: relation.to_string(),
            confidence: 1000,
        }));
    }
    relation_item_for_display_redb(store, display, relation)
}

pub(super) fn resolved_target_id(map: &RepositoryMap, target: &str) -> Option<String> {
    map.matching_target_ids(target)
        .into_iter()
        .find(|candidate| map.graph.nodes.iter().any(|node| node.id == *candidate))
}

pub(super) fn area_for_node(map: &RepositoryMap, node_id: &str) -> Option<String> {
    if let Some(file) = map.files.iter().find(|file| file.id == node_id) {
        return area_name(map, file.area_id.as_deref());
    }
    if let Some(function) = map.functions.iter().find(|function| function.id == node_id) {
        return area_name(map, function.area_id.as_deref());
    }
    if let Some(class) = map.classes.iter().find(|class| class.id == node_id) {
        return area_name(map, class.area_id.as_deref());
    }
    if let Some(doc) = map.docs.iter().find(|doc| doc.id == node_id) {
        return area_name(map, doc.area_id.as_deref());
    }
    if let Some(config) = map.configs.iter().find(|config| config.id == node_id) {
        return area_name(map, config.area_id.as_deref());
    }
    if let Some(area) = map.areas.iter().find(|area| area.id == node_id) {
        return Some(area.name.clone());
    }
    None
}
