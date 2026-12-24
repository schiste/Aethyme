//! Symbols in the scope of a change.

use super::*;

pub fn graph_expand_view(map: &RepositoryMap, target: &str) -> Option<GraphExpandView> {
    let target_view = node_view(map, target)?;
    Some(GraphExpandView {
        target: target_view,
        parents: limited_items(parents_view(map, target).items, 5),
        children: limited_items(children_view(map, target).items, 8),
        callers: limited_items(callers_view(map, target).items, 8),
        callees: limited_items(callees_view(map, target).items, 8),
        docs: limited_items(docs_view(map, target).items, 5),
        configs: limited_items(configs_view(map, target).items, 5),
        risks: risks_for_target(map, target),
    })
}

pub fn graph_expand_view_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<Option<GraphExpandView>, GraphStoreError> {
    let Some(target_view) = node_view_redb(store, target)? else {
        return Ok(None);
    };

    Ok(Some(GraphExpandView {
        target: target_view,
        parents: limited_items(parents_view_redb(store, target)?.items, 5),
        children: limited_items(children_view_redb(store, target)?.items, 8),
        callers: limited_items(callers_view_redb(store, target)?.items, 8),
        callees: limited_items(callees_view_redb(store, target)?.items, 8),
        docs: limited_items(docs_view_redb(store, target)?.items, 5),
        configs: limited_items(configs_view_redb(store, target)?.items, 5),
        risks: risks_for_redb_target(store, target)?,
    }))
}

pub fn graph_overview_view(map: &RepositoryMap) -> RepoOverviewView {
    let overview = build_repo_overview(map, &repo_overview_seed(map));
    RepoOverviewView {
        repo: map.snapshot.repo_name(),
        overview_docs: overview.overview_docs,
        code_areas: overview.code_areas,
        reference_areas: overview.reference_areas,
        subareas: overview.subareas,
        entrypoints: overview.entrypoints,
        key_configs: overview.key_configs,
        representative_code_files: overview.representative_code_files,
        representative_docs: overview.representative_docs,
        signals: evaluate_graph_signals(map),
    }
}
