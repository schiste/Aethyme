//! Symbols in the scope of a change.

use super::*;

pub(super) fn overview_entrypoints_redb(
    overview: &OverviewV2,
    edges: &[Edge],
    entrypoint_limit: usize,
) -> Vec<String> {
    let mut entrypoints = edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter_map(|edge| {
            let display = display_for_overview_redb(overview, edge.to.as_str());
            if is_code_like_path(display.as_str()) {
                Some((edge.confidence, display))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    entrypoints.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    entrypoints
        .into_iter()
        .map(|(_, display)| display)
        .fold(Vec::new(), |mut acc, item| {
            if !acc.contains(&item) && acc.len() < entrypoint_limit {
                acc.push(item);
            }
            acc
        })
}

pub(super) fn overview_key_configs_redb(
    overview: &OverviewV2,
    store: &ReadOnlyGraphStore,
    code_areas: &[String],
    key_config_limit: usize,
) -> Result<Vec<String>, GraphStoreError> {
    let mut key_configs = overview
        .configs
        .iter()
        .filter(|config| {
            if code_areas.is_empty() {
                return config_is_overview_eligible(
                    config.path.as_str(),
                    config.config_type.as_str(),
                );
            }
            config_is_overview_eligible(config.path.as_str(), config.config_type.as_str())
                && config
                    .area_id
                    .as_deref()
                    .map(|area_id| code_areas.iter().any(|area| area_id.ends_with(area)))
                    .unwrap_or(false)
        })
        .map(|config| {
            let score = config_score_redb(
                store,
                config.id.as_str(),
                config.path.as_str(),
                config.config_type.as_str(),
            )?;
            Ok((score, config.config_type.clone(), config.path.clone()))
        })
        .collect::<Result<Vec<_>, GraphStoreError>>()?;
    key_configs.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.2.cmp(&right.2)));

    let mut key_config_paths = Vec::new();
    let mut seen_families = std::collections::BTreeSet::<String>::new();
    let mut seen_paths = std::collections::BTreeSet::<String>::new();
    for (_, config_type, path) in key_configs {
        let family = config_family_key(config_type.as_str(), path.as_str());
        if seen_families.contains(&family) || seen_paths.contains(&path) {
            continue;
        }
        seen_families.insert(family);
        seen_paths.insert(path.clone());
        key_config_paths.push(path);
        if key_config_paths.len() == key_config_limit {
            break;
        }
    }
    Ok(key_config_paths)
}

fn display_for_overview_redb(overview: &OverviewV2, value: &str) -> String {
    overview
        .files
        .iter()
        .find(|file| file.id == value)
        .map(|file| file.path.clone())
        .or_else(|| {
            overview.functions.iter().find_map(|function| {
                if function.id.as_str() == value {
                    Some(format!("{}::{}", function.file_path, function.name))
                } else {
                    None
                }
            })
        })
        .or_else(|| {
            overview.classes.iter().find_map(|class| {
                if class.id.as_str() == value {
                    Some(format!("{}::{}", class.file_path, class.name))
                } else {
                    None
                }
            })
        })
        .or_else(|| {
            overview
                .docs
                .iter()
                .find(|doc| doc.id == value)
                .map(|doc| doc.path.clone())
        })
        .or_else(|| {
            overview
                .configs
                .iter()
                .find(|config| config.id == value)
                .map(|config| config.path.clone())
        })
        .or_else(|| {
            overview.unresolved.iter().find_map(|unresolved| {
                if unresolved.id.as_str() == value {
                    Some(format!("{}::{}", unresolved.file_path, unresolved.name))
                } else {
                    None
                }
            })
        })
        .or_else(|| {
            overview
                .areas
                .iter()
                .find(|area| area.id == value)
                .map(|area| area.name.clone())
        })
        .unwrap_or_else(|| value.to_string())
}

pub(super) fn area_id_for_overview_redb(overview: &OverviewV2, value: &str) -> Option<String> {
    overview
        .files
        .iter()
        .find(|file| file.id == value)
        .and_then(|file| file.area_id.clone())
        .or_else(|| {
            overview
                .functions
                .iter()
                .find(|function| function.id.as_str() == value)
                .and_then(|function| function.area_id.as_ref().map(ToString::to_string))
        })
        .or_else(|| {
            overview
                .classes
                .iter()
                .find(|class| class.id.as_str() == value)
                .and_then(|class| class.area_id.as_ref().map(ToString::to_string))
        })
        .or_else(|| {
            overview
                .docs
                .iter()
                .find(|doc| doc.id == value)
                .and_then(|doc| doc.area_id.clone())
        })
        .or_else(|| {
            overview
                .configs
                .iter()
                .find(|config| config.id == value)
                .and_then(|config| config.area_id.clone())
        })
        .or_else(|| {
            overview
                .unresolved
                .iter()
                .find(|unresolved| unresolved.id.as_str() == value)
                .and_then(|unresolved| unresolved.area_id.as_ref().map(ToString::to_string))
        })
        .or_else(|| {
            overview
                .areas
                .iter()
                .find(|area| area.id == value)
                .map(|area| area.id.clone())
        })
}
