//! Symbols in the scope of a change.

use super::*;

pub(super) fn overview_navigation_items_redb(
    store: &ReadOnlyGraphStore,
) -> Result<Vec<GraphRelationItem>, GraphStoreError> {
    let mut overview = store.overview_v2(overview_view_limits())?;
    overview.areas = store.list_areas(None)?;
    let edges = store.all_edges()?;

    let overview_docs = overview
        .docs
        .iter()
        .filter(|doc| matches!(doc.doc_type.as_str(), "readme" | "architecture"))
        .take(3)
        .collect::<Vec<_>>();

    let navigation_seed = repo_navigation_seed_redb(&overview);
    let code_area_limit = 2;
    let reference_area_limit = 3;
    let entrypoint_limit = 1;
    let key_config_limit = 2;

    let mut area_candidates = overview
        .areas
        .iter()
        .filter(|area| !area.inferred && !area.name.starts_with('.'))
        .map(|area| {
            let score = area_score_redb(&overview, &edges, area.id.as_str(), area.name.as_str());
            let profile = area_profile_redb(&overview, &edges, area.id.as_str());
            (score, profile, area)
        })
        .filter(|(_, _, area)| {
            navigation_seed.iter().any(|item| item == &area.name)
                || overview_docs
                    .iter()
                    .any(|doc| doc.path.starts_with(&format!("{}/", area.name)))
        })
        .collect::<Vec<_>>();
    area_candidates.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| right.1.code_bearing.cmp(&left.1.code_bearing))
            .then_with(|| left.2.name.cmp(&right.2.name))
    });

    let code_areas = select_top_redb_areas(area_candidates.clone(), code_area_limit, true);
    let reference_areas = select_top_redb_areas(area_candidates, reference_area_limit, false);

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
            Ok((score, config.config_type.clone(), config))
        })
        .collect::<Result<Vec<_>, GraphStoreError>>()?;
    key_configs.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.2.path.cmp(&right.2.path))
    });

    let mut selected_configs = Vec::new();
    let mut seen_config_families = std::collections::BTreeSet::<String>::new();
    let mut seen_config_paths = std::collections::BTreeSet::<String>::new();
    for (_, config_type, config) in key_configs {
        let family = config_family_key(config_type.as_str(), config.path.as_str());
        if seen_config_families.contains(&family) || seen_config_paths.contains(&config.path) {
            continue;
        }
        seen_config_families.insert(family);
        seen_config_paths.insert(config.path.clone());
        selected_configs.push(config);
        if selected_configs.len() == key_config_limit {
            break;
        }
    }

    let entrypoint_paths = overview_entrypoints_redb(&overview, &edges, entrypoint_limit);
    let entrypoints = entrypoint_paths.iter().collect::<Vec<_>>();

    let representative_code_files = navigation_seed
        .iter()
        .filter(|item| is_code_like_path(item))
        .take(5)
        .collect::<Vec<_>>();
    let representative_docs = navigation_seed
        .iter()
        .filter(|item| is_doc_like_path(item))
        .take(5)
        .collect::<Vec<_>>();

    let mut items = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for doc in overview_docs {
        push_unique_overview_item(&mut items, &mut seen, &doc.id, "doc", &doc.path);
    }
    for area_name in code_areas.iter().chain(reference_areas.iter()) {
        if let Some(area) = overview.areas.iter().find(|area| &area.name == area_name) {
            push_unique_overview_item(&mut items, &mut seen, &area.id, "area", &area.name);
        }
    }
    for config in selected_configs {
        push_unique_overview_item(&mut items, &mut seen, &config.id, "config", &config.path);
    }
    for path in entrypoints
        .into_iter()
        .map(String::as_str)
        .chain(representative_code_files.into_iter().map(String::as_str))
        .chain(representative_docs.into_iter().map(String::as_str))
    {
        if seen.contains(path) {
            continue;
        }
        if let Some(item) = overview_item_for_path(store, path)? {
            seen.insert(item.display.clone());
            items.push(item);
        }
    }
    Ok(items)
}

pub(super) fn repo_name_redb(overview: &OverviewV2) -> String {
    overview
        .repository
        .as_ref()
        .map(|repo| repo.name.clone())
        .or_else(|| {
            overview.repo.as_ref().and_then(|meta| {
                std::path::Path::new(&meta.root_path)
                    .file_name()
                    .and_then(|value| value.to_str())
                    .map(ToString::to_string)
            })
        })
        .unwrap_or_else(|| "repo".to_string())
}

pub(super) fn overview_view_limits() -> OverviewV2Limits {
    OverviewV2Limits {
        area_limit: usize::MAX,
        directory_limit: 0,
        entrypoint_limit: usize::MAX,
        risk_limit: 0,
        file_limit: usize::MAX,
        function_limit: usize::MAX,
        class_limit: usize::MAX,
        doc_limit: usize::MAX,
        config_limit: usize::MAX,
        surface_limit: usize::MAX,
        unresolved_limit: usize::MAX,
    }
}
