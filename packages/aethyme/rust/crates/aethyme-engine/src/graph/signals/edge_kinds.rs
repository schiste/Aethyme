//! Scores and levels.

use super::*;

fn is_surface_flow_edge(kind: &EdgeKind) -> bool {
    // Tests edges describe verification relationships, not runtime surface
    // flow or coupling, so they intentionally stay outside these signals.
    matches!(
        kind,
        EdgeKind::Authorizes
            | EdgeKind::Exposes
            | EdgeKind::ForwardsTo
            | EdgeKind::InstallsMiddleware
            | EdgeKind::IssuesCredential
            | EdgeKind::RewritesHeader
            | EdgeKind::StoresCredential
            | EdgeKind::TestedBy
            | EdgeKind::UsesCredential
            | EdgeKind::ValidatesCredential
    )
}

pub(super) fn is_signal_semantic_edge(kind: &EdgeKind) -> bool {
    matches!(
        kind,
        EdgeKind::Imports
            | EdgeKind::Calls
            | EdgeKind::References
            | EdgeKind::Configures
            | EdgeKind::Documents
    ) || is_surface_flow_edge(kind)
}

pub(super) fn is_signal_coupling_edge(kind: &EdgeKind) -> bool {
    matches!(
        kind,
        EdgeKind::Calls | EdgeKind::References | EdgeKind::Configures | EdgeKind::EntrypointFor
    ) || is_surface_flow_edge(kind)
}

pub(super) fn is_signal_extraction_edge(kind: &EdgeKind) -> bool {
    matches!(kind, EdgeKind::Imports | EdgeKind::Defines) || is_surface_flow_edge(kind)
}
