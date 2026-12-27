//! Building the graph.

use super::*;

pub(super) fn surface_from_schema_node(
    node: &Node,
    file: &FileNode,
) -> Option<(String, SurfaceNode)> {
    let (kind, value) = match node {
        Node::BehaviorTestSurface(value) => (SurfaceKind::BehaviorTestSurface, value),
        Node::CliSurface(value) => (SurfaceKind::CliSurface, value),
        Node::CredentialOperation(value) => (SurfaceKind::CredentialOperation, value),
        Node::JobSurface(value) => (SurfaceKind::JobSurface, value),
        Node::MiddlewareInstallation(value) => (SurfaceKind::MiddlewareInstallation, value),
        Node::ProxySurface(value) => (SurfaceKind::ProxySurface, value),
        Node::QueueSurface(value) => (SurfaceKind::QueueSurface, value),
        Node::RouteSurface(value) => (SurfaceKind::RouteSurface, value),
        Node::WebhookSurface(value) => (SurfaceKind::WebhookSurface, value),
        Node::WorkerSurface(value) => (SurfaceKind::WorkerSurface, value),
        _ => return None,
    };
    let schema_id = value.id().as_str().to_string();
    let metadata = value
        .metadata()
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    Some((
        schema_id.clone(),
        SurfaceNode {
            id: InternedStr::from(schema_id),
            kind,
            name: InternedStr::from(value.name()),
            file_id: InternedStr::from(file.id.clone()),
            file_path: InternedStr::from(file.path.clone()),
            area_id: file.area_id.clone().map(InternedStr::from),
            language: InternedStr::from(
                file.language
                    .clone()
                    .unwrap_or_else(|| "unknown".to_string()),
            ),
            line: value.source_range().start_line() as usize,
            detail: InternedStr::from(value.detail()),
            metadata,
        },
    ))
}

pub(super) fn unresolved_from_schema_node(
    node: &Node,
    file: &FileNode,
    model_id_by_schema: &HashMap<String, String>,
) -> Option<(String, UnresolvedNode)> {
    let Node::UnresolvedSymbol(value) = node else {
        return None;
    };
    let schema_id = value.id().as_str().to_string();
    let referenced_from_id = model_id_by_schema
        .get(value.referenced_from_id().as_str())
        .cloned()
        .unwrap_or_else(|| value.referenced_from_id().as_str().to_string());
    let expected_kind = value
        .expected_kind()
        .map(|kind| InternedStr::from(kind.name()));
    let unresolved = UnresolvedNode::new(
        InternedStr::from(schema_id.clone()),
        InternedStr::from(value.name()),
        expected_kind,
        InternedStr::from(referenced_from_id),
        InternedStr::from(file.id.clone()),
        InternedStr::from(file.path.clone()),
        file.area_id.clone().map(InternedStr::from),
        InternedStr::from(
            file.language
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        ),
    );
    Some((schema_id, unresolved))
}
