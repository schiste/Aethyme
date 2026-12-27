//! Counting and merging symbol match signals.

use super::*;

pub(in crate::store::redb::graph_store) fn stored_kind_from_surface_kind(
    kind: SurfaceKind,
) -> StoredNodeKind {
    match kind {
        SurfaceKind::BehaviorTestSurface => StoredNodeKind::BehaviorTestSurface,
        SurfaceKind::CliSurface => StoredNodeKind::CliSurface,
        SurfaceKind::CredentialOperation => StoredNodeKind::CredentialOperation,
        SurfaceKind::JobSurface => StoredNodeKind::JobSurface,
        SurfaceKind::MiddlewareInstallation => StoredNodeKind::MiddlewareInstallation,
        SurfaceKind::ProxySurface => StoredNodeKind::ProxySurface,
        SurfaceKind::QueueSurface => StoredNodeKind::QueueSurface,
        SurfaceKind::RouteSurface => StoredNodeKind::RouteSurface,
        SurfaceKind::WebhookSurface => StoredNodeKind::WebhookSurface,
        SurfaceKind::WorkerSurface => StoredNodeKind::WorkerSurface,
    }
}

pub(in crate::store::redb::graph_store) fn is_surface_stored_kind(kind: StoredNodeKind) -> bool {
    matches!(
        kind,
        StoredNodeKind::BehaviorTestSurface
            | StoredNodeKind::CliSurface
            | StoredNodeKind::CredentialOperation
            | StoredNodeKind::JobSurface
            | StoredNodeKind::MiddlewareInstallation
            | StoredNodeKind::ProxySurface
            | StoredNodeKind::QueueSurface
            | StoredNodeKind::RouteSurface
            | StoredNodeKind::WebhookSurface
            | StoredNodeKind::WorkerSurface
    )
}
