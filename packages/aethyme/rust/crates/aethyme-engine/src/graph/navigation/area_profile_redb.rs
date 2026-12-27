//! Symbols in the scope of a change.

use super::*;

pub(super) fn area_profile_redb(
    overview: &OverviewV2,
    edges: &[Edge],
    area_id: &str,
) -> RedbAreaProfile {
    let source_count = overview
        .files
        .iter()
        .filter(|file| file.area_id.as_deref() == Some(area_id))
        .filter(|file| matches!(file.role, FileRole::Source))
        .count();
    let function_count = overview
        .functions
        .iter()
        .filter(|function| function.area_id.as_deref() == Some(area_id))
        .count();
    let class_count = overview
        .classes
        .iter()
        .filter(|class| class.area_id.as_deref() == Some(area_id))
        .count();
    let entrypoint_count = edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter(|edge| {
            area_id_for_overview_redb(overview, edge.from.as_str()).as_deref() == Some(area_id)
                || area_id_for_overview_redb(overview, edge.to.as_str()).as_deref() == Some(area_id)
        })
        .count();

    RedbAreaProfile {
        code_bearing: source_count > 0
            || function_count > 0
            || class_count > 0
            || entrypoint_count > 0,
    }
}

pub(super) fn config_score_redb(
    store: &ReadOnlyGraphStore,
    config_id: &str,
    config_path: &str,
    config_type: &str,
) -> Result<i32, GraphStoreError> {
    let mut entrypoint_code_targets = 0;
    let mut entrypoint_area_targets = 0;
    let mut configures_code_targets = 0;
    let mut configures_area_targets = 0;

    for relation in store.neighbors(config_id, NeighborDirection::Outgoing, None)? {
        let target_kind = store
            .get_node(relation.other.as_str())?
            .map(|node| node.kind());
        let target_is_code_artifact = matches!(
            target_kind,
            Some(StoredNodeKind::File | StoredNodeKind::Function | StoredNodeKind::Class)
        );
        let target_is_area = matches!(target_kind, Some(StoredNodeKind::Area));
        match relation.kind {
            EdgeKind::EntrypointFor if target_is_code_artifact => entrypoint_code_targets += 1,
            EdgeKind::EntrypointFor if target_is_area => entrypoint_area_targets += 1,
            EdgeKind::Configures if target_is_code_artifact => configures_code_targets += 1,
            EdgeKind::Configures if target_is_area => configures_area_targets += 1,
            _ => {}
        }
    }

    let relationship_score = entrypoint_code_targets.min(2) * 28
        + entrypoint_area_targets.min(1) * 6
        + configures_code_targets.min(3) * 10
        + configures_area_targets.min(1) * 4;
    let path_bonus = if config_path.ends_with("Cargo.toml") {
        18
    } else if config_path.ends_with("package.json") {
        14
    } else if config_path.ends_with("project.godot") {
        8
    } else {
        0
    };

    Ok(relationship_score + config_weight(config_type) + path_bonus)
}
