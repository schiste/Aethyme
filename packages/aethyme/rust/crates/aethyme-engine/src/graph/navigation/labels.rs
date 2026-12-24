//! Symbols in the scope of a change.

use super::*;

pub(super) fn area_name(map: &RepositoryMap, area_id: Option<&str>) -> Option<String> {
    let area_id = area_id?;
    map.areas
        .iter()
        .find(|area| area.id == area_id)
        .map(|area| area.name.clone())
}

pub(super) fn graph_kind(node: &crate::model::graph::GraphNode) -> String {
    match node.kind {
        crate::model::graph::GraphNodeKind::Repo => "repo",
        crate::model::graph::GraphNodeKind::Area => "area",
        crate::model::graph::GraphNodeKind::Directory => "directory",
        crate::model::graph::GraphNodeKind::File => "file",
        crate::model::graph::GraphNodeKind::Class => "class",
        crate::model::graph::GraphNodeKind::Function => "function",
        crate::model::graph::GraphNodeKind::Doc => "doc",
        crate::model::graph::GraphNodeKind::Config => "config",
        crate::model::graph::GraphNodeKind::BehaviorTestSurface => "behavior_test_surface",
        crate::model::graph::GraphNodeKind::CliSurface => "cli_surface",
        crate::model::graph::GraphNodeKind::CredentialOperation => "credential_operation",
        crate::model::graph::GraphNodeKind::JobSurface => "job_surface",
        crate::model::graph::GraphNodeKind::MiddlewareInstallation => "middleware_installation",
        crate::model::graph::GraphNodeKind::ProxySurface => "proxy_surface",
        crate::model::graph::GraphNodeKind::QueueSurface => "queue_surface",
        crate::model::graph::GraphNodeKind::RouteSurface => "route_surface",
        crate::model::graph::GraphNodeKind::WebhookSurface => "webhook_surface",
        crate::model::graph::GraphNodeKind::WorkerSurface => "worker_surface",
    }
    .to_string()
}

pub(super) fn task_navigation_order(
    map: &RepositoryMap,
    task: &TaskInput,
    anchors: &[Anchor],
) -> Vec<String> {
    if task.kind.is_change_task() {
        change_task_order(map, anchors)
    } else {
        navigation_order(anchors)
    }
}

pub(crate) fn task_navigation_order_redb(
    store: &ReadOnlyGraphStore,
    task: &TaskInput,
    anchors: &[Anchor],
) -> Result<Vec<String>, GraphStoreError> {
    if task.kind.is_change_task() {
        change_task_order_redb(store, anchors)
    } else {
        Ok(navigation_order(anchors))
    }
}
