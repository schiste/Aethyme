//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn surface_flow_edge_kinds() -> Vec<EdgeKind> {
    // Tests is intentionally absent: it is test-to-subject evidence, not a
    // runtime flow edge.
    vec![
        EdgeKind::Authorizes,
        EdgeKind::Exposes,
        EdgeKind::ForwardsTo,
        EdgeKind::InstallsMiddleware,
        EdgeKind::IssuesCredential,
        EdgeKind::RewritesHeader,
        EdgeKind::StoresCredential,
        EdgeKind::TestedBy,
        EdgeKind::UsesCredential,
        EdgeKind::ValidatesCredential,
    ]
}

pub(in crate::store::redb::graph_store) fn credential_edge_kinds() -> Vec<EdgeKind> {
    vec![
        EdgeKind::Authorizes,
        EdgeKind::IssuesCredential,
        EdgeKind::RewritesHeader,
        EdgeKind::StoresCredential,
        EdgeKind::UsesCredential,
        EdgeKind::ValidatesCredential,
    ]
}

pub(in crate::store::redb::graph_store) fn middleware_edge_kinds() -> Vec<EdgeKind> {
    vec![
        EdgeKind::Authorizes,
        EdgeKind::InstallsMiddleware,
        EdgeKind::RewritesHeader,
        EdgeKind::UsesCredential,
        EdgeKind::ValidatesCredential,
    ]
}

pub(in crate::store::redb::graph_store) fn relation_kinds_for_node_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
    allowed: &[EdgeKind],
) -> Result<Vec<EdgeKind>, GraphStoreError> {
    let mut out = Vec::new();
    for direction in [NeighborDirection::Outgoing, NeighborDirection::Incoming] {
        for edge in neighbors_from(db, id, direction, None)? {
            if allowed.contains(&edge.kind) {
                push_unique_edge_kind(&mut out, edge.kind);
            }
        }
    }
    Ok(out)
}
