//! Finishing the builder and making nodes.

use super::*;

impl<'a> SurfaceBuilder<'a> {
    pub(in crate::surface_flow) fn finish(self) -> LanguageIndexResult {
        LanguageIndexResult {
            additional_nodes: self.nodes,
            additional_edges: self.edges,
        }
    }
}

pub(in crate::surface_flow) fn node_for_kind(kind: NodeKind, surface: SurfaceFlowNode) -> Node {
    match kind {
        NodeKind::BehaviorTestSurface => Node::BehaviorTestSurface(surface),
        NodeKind::CliSurface => Node::CliSurface(surface),
        NodeKind::CredentialOperation => Node::CredentialOperation(surface),
        NodeKind::JobSurface => Node::JobSurface(surface),
        NodeKind::MiddlewareInstallation => Node::MiddlewareInstallation(surface),
        NodeKind::ProxySurface => Node::ProxySurface(surface),
        NodeKind::QueueSurface => Node::QueueSurface(surface),
        NodeKind::RouteSurface => Node::RouteSurface(surface),
        NodeKind::WebhookSurface => Node::WebhookSurface(surface),
        NodeKind::WorkerSurface => Node::WorkerSurface(surface),
        _ => unreachable!("surface-flow builder called with non-surface kind"),
    }
}
