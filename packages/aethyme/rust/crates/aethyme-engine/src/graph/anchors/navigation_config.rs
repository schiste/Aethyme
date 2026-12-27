//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn navigation_config_anchors(
    map: &RepositoryMap,
    task: &TaskInput,
    queries: &[String],
    limit: usize,
) -> Vec<Anchor> {
    let mut anchors = config_anchors(map, task, queries, limit.max(3));
    anchors.retain(|anchor| anchor.reason.contains("manifest"));
    anchors.truncate(limit);
    anchors
}

pub(super) fn navigation_config_anchors_redb(
    store: &ReadOnlyGraphStore,
    overview: &OverviewV2,
    task: &TaskInput,
    queries: &[String],
    limit: usize,
) -> Result<Vec<Anchor>, GraphStoreError> {
    let mut anchors = config_anchors_redb(store, overview, task, queries, limit.max(3))?;
    anchors.retain(|anchor| anchor.reason.contains("manifest"));
    anchors.truncate(limit);
    Ok(anchors)
}
