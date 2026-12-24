//! Symbols in the scope of a change.

use super::*;

pub(super) fn overview_navigation_order(view: &RepoOverviewView) -> Vec<String> {
    let mut order = Vec::new();
    for item in view
        .overview_docs
        .iter()
        .chain(view.code_areas.iter())
        .chain(view.reference_areas.iter())
        .chain(view.subareas.iter())
        .chain(view.key_configs.iter())
        .chain(view.entrypoints.iter())
        .chain(view.representative_code_files.iter())
        .chain(view.representative_docs.iter())
    {
        if !order.contains(item) {
            order.push(item.clone());
        }
    }
    order
}

pub(super) fn push_unique_overview_item(
    items: &mut Vec<GraphRelationItem>,
    seen: &mut std::collections::BTreeSet<String>,
    id: &str,
    kind: &str,
    display: &str,
) {
    if !seen.insert(display.to_string()) {
        return;
    }
    items.push(GraphRelationItem {
        id: id.to_string(),
        kind: kind.to_string(),
        display: display.to_string(),
        relation: "next".to_string(),
        confidence: 1000,
    });
}

pub(super) fn overview_item_for_path(
    store: &ReadOnlyGraphStore,
    path: &str,
) -> Result<Option<GraphRelationItem>, GraphStoreError> {
    for doc in store
        .overview_v2(OverviewV2Limits {
            area_limit: 0,
            directory_limit: 0,
            entrypoint_limit: 0,
            risk_limit: 0,
            file_limit: 0,
            function_limit: 0,
            class_limit: 0,
            doc_limit: 500,
            config_limit: 0,
            surface_limit: 0,
            unresolved_limit: 0,
        })?
        .docs
    {
        if doc.path == path {
            return Ok(Some(GraphRelationItem {
                id: doc.id,
                kind: "doc".to_string(),
                display: doc.path,
                relation: "next".to_string(),
                confidence: 1000,
            }));
        }
    }

    relation_item_for_display_redb(store, path, "next")
}

pub(super) fn repo_navigation_seed_redb(overview: &OverviewV2) -> Vec<String> {
    overview_seed(
        &overview.docs,
        &overview.areas,
        &overview.functions,
        overview.configs.iter().map(|config| config.path.as_str()),
    )
}
