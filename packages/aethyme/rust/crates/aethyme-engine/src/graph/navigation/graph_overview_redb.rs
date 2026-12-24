//! Symbols in the scope of a change.

use super::*;

pub fn graph_overview_view_redb(
    store: &ReadOnlyGraphStore,
) -> Result<RepoOverviewView, GraphStoreError> {
    let signals = evaluate_graph_signals_redb(store)?;
    let mut overview = store.overview_v2(overview_view_limits())?;
    overview.areas = store.list_areas(None)?;
    let edges = store.all_edges()?;
    let navigation_seed = repo_navigation_seed_redb(&overview);

    let code_area_limit = if signals.boundary_clarity.score < 55 {
        2
    } else {
        3
    };
    let reference_area_limit = if signals.parser_visibility.score < 60 {
        3
    } else {
        2
    };
    let entrypoint_limit = if signals.entrypoint_clarity.score >= 70 {
        3
    } else {
        1
    };
    let key_config_limit = if signals.config_hygiene.score >= 70 {
        3
    } else {
        2
    };

    let overview_docs = overview
        .docs
        .iter()
        .filter(|doc| matches!(doc.doc_type.as_str(), "readme" | "architecture"))
        .map(|doc| doc.path.clone())
        .take(3)
        .collect::<Vec<_>>();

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
                    .any(|path| path.starts_with(&format!("{}/", area.name)))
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

    let mut subarea_candidates = overview
        .areas
        .iter()
        .filter(|area| area.inferred)
        .map(|area| {
            (
                subarea_score_redb(&overview, area.id.as_str(), area.name.as_str()),
                area.name.clone(),
            )
        })
        .filter(|(_, name)| {
            code_areas
                .iter()
                .any(|area| name.starts_with(&format!("{area}/")) || name == area)
        })
        .collect::<Vec<_>>();
    subarea_candidates
        .sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let subareas = subarea_candidates
        .into_iter()
        .take(4)
        .map(|(_, name)| name)
        .collect::<Vec<_>>();

    let entrypoints = overview_entrypoints_redb(&overview, &edges, entrypoint_limit);
    let key_configs = overview_key_configs_redb(&overview, store, &code_areas, key_config_limit)?;

    let representative_code_files = navigation_seed
        .iter()
        .filter(|item| is_code_like_path(item))
        .take(5)
        .cloned()
        .collect::<Vec<_>>();
    let representative_docs = navigation_seed
        .iter()
        .filter(|item| is_doc_like_path(item))
        .take(5)
        .cloned()
        .collect::<Vec<_>>();

    Ok(RepoOverviewView {
        repo: repo_name_redb(&overview),
        overview_docs,
        code_areas,
        reference_areas,
        subareas,
        entrypoints,
        key_configs,
        representative_code_files,
        representative_docs,
        signals,
    })
}
