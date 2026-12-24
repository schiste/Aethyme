//! Path classification.

use super::*;

pub(super) fn config_score(
    map: &RepositoryMap,
    config_id: &str,
    config_path: &str,
    config_type: &str,
) -> i32 {
    let mut entrypoint_code_targets = 0;
    let mut entrypoint_area_targets = 0;
    let mut configures_code_targets = 0;
    let mut configures_area_targets = 0;

    for edge in map.edges.iter().filter(|edge| edge.from == config_id) {
        let target_is_code_artifact =
            map.files.iter().any(|file| {
                file.id == edge.to && matches!(file.role, FileRole::Source | FileRole::Test)
            }) || map.functions.iter().any(|function| function.id == edge.to)
                || map.classes.iter().any(|class| class.id == edge.to);
        let target_is_area = map.areas.iter().any(|area| area.id == edge.to);

        match edge.kind {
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

    relationship_score + config_weight(config_type) + path_bonus
}

pub(in crate::graph) fn config_weight(config_type: &str) -> i32 {
    match config_type {
        "manifest" => 12,
        "project" => 10,
        "runtime" => 8,
        "toml" => 6,
        "yaml" => 5,
        "config" => 4,
        "json" => 2,
        _ => 1,
    }
}

pub(in crate::graph) fn config_family_key(config_type: &str, path: &str) -> String {
    let basename = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    format!("{config_type}:{basename}")
}

pub(in crate::graph) fn config_is_overview_eligible(path: &str, config_type: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    if lowered.contains("autosave") || lowered.contains("/cache/") || lowered.contains("/tmp/") {
        return false;
    }

    match config_type {
        "manifest" | "project" | "runtime" | "toml" | "yaml" | "config" => true,
        "json" => {
            let basename = lowered.rsplit('/').next().unwrap_or(lowered.as_str());
            basename.contains("config")
                || basename.contains("settings")
                || basename.contains("package")
                || basename.contains("manifest")
                || basename.contains("project")
                || basename.contains("schema")
                || basename.contains("template")
        }
        _ => false,
    }
}
