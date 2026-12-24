//! The primary areas of a pack.

use super::*;

pub(super) fn overview_v2_all_redb(
    store: &ReadOnlyGraphStore,
) -> Result<OverviewV2, GraphStoreError> {
    let mut overview = store.overview_v2(OverviewV2Limits {
        area_limit: usize::MAX,
        directory_limit: usize::MAX,
        entrypoint_limit: usize::MAX,
        risk_limit: usize::MAX,
        file_limit: usize::MAX,
        function_limit: usize::MAX,
        class_limit: usize::MAX,
        doc_limit: usize::MAX,
        config_limit: usize::MAX,
        surface_limit: usize::MAX,
        unresolved_limit: usize::MAX,
    })?;
    overview.areas = store.list_areas(None)?;
    Ok(overview)
}

pub(super) fn pack_summary_redb(overview: &OverviewV2) -> crate::context_pack::PackSummary {
    let mut languages = overview
        .repo
        .as_ref()
        .map(|repo| repo.languages.clone())
        .unwrap_or_default();
    if languages.is_empty() {
        languages = overview
            .files
            .iter()
            .filter_map(|file| file.language.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    }

    let top_level_dirs = overview
        .files
        .iter()
        .filter_map(|file| file.path.split_once('/').map(|(dir, _)| dir.to_string()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    let readme_path = overview
        .docs
        .iter()
        .find(|doc| doc.doc_type == "readme")
        .map(|doc| doc.path.clone())
        .or_else(|| {
            overview
                .files
                .iter()
                .find(|file| {
                    file.path
                        .rsplit('/')
                        .next()
                        .is_some_and(|name| name.eq_ignore_ascii_case("README.md"))
                })
                .map(|file| file.path.clone())
        });

    crate::context_pack::PackSummary {
        snapshot: crate::context_pack::PackSnapshot {
            languages,
            top_level_dirs,
            readme_path,
        },
        files_count: overview.files.len(),
        functions_count: overview.functions.len(),
        classes_count: overview.classes.len(),
        docs_count: overview.docs.len(),
        configs_count: overview.configs.len(),
    }
}

pub(super) fn overview_dependencies_redb(
    store: &ReadOnlyGraphStore,
    overview: &RepoOverview,
) -> Result<Vec<DependencyEdge>, GraphStoreError> {
    let focus = overview
        .code_areas
        .iter()
        .chain(overview.entrypoints.iter())
        .chain(overview.representative_code_files.iter())
        .cloned()
        .collect::<Vec<_>>();
    let mut edges = Vec::new();
    for focus_item in focus {
        for source_id in matching_target_ids_redb(store, &focus_item)? {
            for edge in store.neighbors(&source_id, NeighborDirection::Outgoing, None)? {
                if !matches!(
                    edge.kind,
                    EdgeKind::Contains
                        | EdgeKind::Defines
                        | EdgeKind::EntrypointFor
                        | EdgeKind::Configures
                ) {
                    continue;
                }
                let target = display_for_redb_id(store, edge.other.as_str())?;
                if target.starts_with("doc:") || target.starts_with("repo:") {
                    continue;
                }
                edges.push(DependencyEdge {
                    from: display_for_redb_id(store, &source_id)?,
                    to: target,
                    kind: edge_kind_label(&edge.kind).to_string(),
                });
            }
        }
    }
    edges.sort();
    edges.dedup();
    edges.truncate(6);
    Ok(edges)
}

pub(super) fn overview_impact_redb(overview: &RepoOverview) -> Vec<ImpactItem> {
    overview
        .entrypoints
        .iter()
        .take(2)
        .map(|entry| ImpactItem {
            symbol: entry.clone(),
            file: entry.clone(),
            reason: "entrypoint candidate".to_string(),
        })
        .collect()
}
