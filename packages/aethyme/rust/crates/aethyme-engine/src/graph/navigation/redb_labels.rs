//! Symbols in the scope of a change.

use super::*;

pub(super) fn redb_area_name(
    store: &ReadOnlyGraphStore,
    node: &NodeDisplay,
) -> Result<Option<String>, GraphStoreError> {
    if node.kind == StoredNodeKind::Area {
        return Ok(Some(node.name.clone()));
    }

    let Some(area_id) = node.area_id.as_deref() else {
        return Ok(None);
    };
    Ok(store.node_display(area_id)?.map(|area| area.name))
}

pub(super) fn redb_annotations(
    store: &ReadOnlyGraphStore,
    node: &NodeDisplay,
) -> Result<Vec<String>, GraphStoreError> {
    let mut annotations = Vec::new();

    if node.kind == StoredNodeKind::File
        && let Some(path) = node.path.as_deref()
    {
        for risk in store.risk_for_node_or_path(&node.id)? {
            if risk.scope == path {
                annotations.push(format!(
                    "risk: {}",
                    format!("{:?}", risk.area).to_ascii_lowercase()
                ));
            }
        }
    }

    match store.get_node(&node.id)? {
        Some(StoredNode::Doc(doc)) => {
            annotations.push(format!("doc_type: {}", doc.doc_type));
        }
        Some(StoredNode::Config(config)) => {
            annotations.push(format!("config_type: {}", config.config_type));
        }
        _ => {}
    }

    if !store
        .neighbors(
            &node.id,
            NeighborDirection::Outgoing,
            Some(EdgeKind::EntrypointFor),
        )?
        .is_empty()
    {
        annotations.push("navigation: entrypoint".to_string());
    }

    annotations.sort();
    annotations.dedup();
    Ok(annotations)
}

pub(super) fn redb_node_source_confidence(kind: StoredNodeKind) -> (&'static str, u16) {
    match kind {
        StoredNodeKind::Repository
        | StoredNodeKind::Area
        | StoredNodeKind::Directory
        | StoredNodeKind::File => ("structure", 1000),
        StoredNodeKind::Function | StoredNodeKind::Class => ("code", 1000),
        StoredNodeKind::Doc => ("docs", 900),
        StoredNodeKind::Config => ("config", 900),
        StoredNodeKind::BehaviorTestSurface
        | StoredNodeKind::CliSurface
        | StoredNodeKind::CredentialOperation
        | StoredNodeKind::JobSurface
        | StoredNodeKind::MiddlewareInstallation
        | StoredNodeKind::ProxySurface
        | StoredNodeKind::QueueSurface
        | StoredNodeKind::RouteSurface
        | StoredNodeKind::WebhookSurface
        | StoredNodeKind::WorkerSurface => ("surface-flow", 850),
        StoredNodeKind::Unresolved => ("unresolved", 500),
    }
}

pub(super) fn redb_kind_label(kind: StoredNodeKind) -> &'static str {
    match kind {
        StoredNodeKind::Repository => "repo",
        StoredNodeKind::Directory => "directory",
        StoredNodeKind::File => "file",
        StoredNodeKind::Area => "area",
        StoredNodeKind::Function => "function",
        StoredNodeKind::Class => "class",
        StoredNodeKind::Doc => "doc",
        StoredNodeKind::Config => "config",
        StoredNodeKind::BehaviorTestSurface => "behavior_test_surface",
        StoredNodeKind::CliSurface => "cli_surface",
        StoredNodeKind::CredentialOperation => "credential_operation",
        StoredNodeKind::JobSurface => "job_surface",
        StoredNodeKind::MiddlewareInstallation => "middleware_installation",
        StoredNodeKind::ProxySurface => "proxy_surface",
        StoredNodeKind::QueueSurface => "queue_surface",
        StoredNodeKind::RouteSurface => "route_surface",
        StoredNodeKind::WebhookSurface => "webhook_surface",
        StoredNodeKind::WorkerSurface => "worker_surface",
        StoredNodeKind::Unresolved => "unresolved",
    }
}
