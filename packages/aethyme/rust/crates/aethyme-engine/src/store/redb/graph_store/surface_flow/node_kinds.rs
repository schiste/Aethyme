//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn is_ingress_candidate_kind(kind: StoredNodeKind) -> bool {
    matches!(
        kind,
        StoredNodeKind::File
            | StoredNodeKind::RouteSurface
            | StoredNodeKind::WorkerSurface
            | StoredNodeKind::ProxySurface
            | StoredNodeKind::WebhookSurface
            | StoredNodeKind::CliSurface
            | StoredNodeKind::JobSurface
            | StoredNodeKind::QueueSurface
    )
}

pub(in crate::store::redb::graph_store) fn is_credential_candidate_kind(
    kind: StoredNodeKind,
) -> bool {
    matches!(
        kind,
        StoredNodeKind::File
            | StoredNodeKind::Function
            | StoredNodeKind::Class
            | StoredNodeKind::RouteSurface
            | StoredNodeKind::WorkerSurface
            | StoredNodeKind::ProxySurface
            | StoredNodeKind::WebhookSurface
            | StoredNodeKind::MiddlewareInstallation
            | StoredNodeKind::CredentialOperation
    )
}

pub(in crate::store::redb::graph_store) fn is_surface_or_file_kind(kind: StoredNodeKind) -> bool {
    kind == StoredNodeKind::File || is_surface_stored_kind(kind)
}
