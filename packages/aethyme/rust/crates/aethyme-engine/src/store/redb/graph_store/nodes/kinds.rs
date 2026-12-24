//! What a node is shown as.

use super::*;

pub(in crate::store::redb::graph_store) fn area_depth(area: &AreaNode) -> u32 {
    (area.path_prefix.matches('/').count() + 1) as u32
}

pub(in crate::store::redb::graph_store) fn node_kind_from_id(id: &str) -> Option<StoredNodeKind> {
    if id.starts_with("repo:") {
        Some(StoredNodeKind::Repository)
    } else if id.starts_with("dir:") {
        Some(StoredNodeKind::Directory)
    } else if id.starts_with("file:") {
        Some(StoredNodeKind::File)
    } else if id.starts_with("area:") {
        Some(StoredNodeKind::Area)
    } else if id.starts_with("fn:") {
        Some(StoredNodeKind::Function)
    } else if id.starts_with("class:") {
        Some(StoredNodeKind::Class)
    } else if id.starts_with("doc:") {
        Some(StoredNodeKind::Doc)
    } else if id.starts_with("config:") {
        Some(StoredNodeKind::Config)
    } else if id.starts_with("behavior_test_surface:") {
        Some(StoredNodeKind::BehaviorTestSurface)
    } else if id.starts_with("cli_surface:") {
        Some(StoredNodeKind::CliSurface)
    } else if id.starts_with("credential_operation:") {
        Some(StoredNodeKind::CredentialOperation)
    } else if id.starts_with("job_surface:") {
        Some(StoredNodeKind::JobSurface)
    } else if id.starts_with("middleware_installation:") {
        Some(StoredNodeKind::MiddlewareInstallation)
    } else if id.starts_with("proxy_surface:") {
        Some(StoredNodeKind::ProxySurface)
    } else if id.starts_with("queue_surface:") {
        Some(StoredNodeKind::QueueSurface)
    } else if id.starts_with("route_surface:") {
        Some(StoredNodeKind::RouteSurface)
    } else if id.starts_with("webhook_surface:") {
        Some(StoredNodeKind::WebhookSurface)
    } else if id.starts_with("worker_surface:") {
        Some(StoredNodeKind::WorkerSurface)
    } else if id.starts_with("unresolved_symbol:") || id.starts_with("import:") {
        Some(StoredNodeKind::Unresolved)
    } else {
        None
    }
}
