//! Building the graph.

use super::*;

pub(super) fn build_graph_with_profile(
    map: &RepositoryMap,
) -> (NormalizedGraph, GraphBuildProfile) {
    let nodes_started = Instant::now();
    let mut nodes = Vec::new();
    let repo_name = map.snapshot.repo_name();
    nodes.push(GraphNode {
        id: format!("repo:{repo_name}"),
        kind: GraphNodeKind::Repo,
        label: repo_name,
        path: Some(map.snapshot.root.clone()),
        language: None,
        confidence: 1000,
        source: "structure".to_string(),
        metadata: std::collections::BTreeMap::new(),
    });

    for area in &map.areas {
        let mut metadata = std::collections::BTreeMap::new();
        metadata.insert("inferred".to_string(), area.inferred.to_string());
        nodes.push(GraphNode {
            id: area.id.clone(),
            kind: GraphNodeKind::Area,
            label: area.name.clone(),
            path: Some(area.path_prefix.clone()),
            language: None,
            confidence: 1000,
            source: "structure".to_string(),
            metadata,
        });
    }
    for directory in &map.directories {
        nodes.push(GraphNode {
            id: directory.id.clone(),
            kind: GraphNodeKind::Directory,
            label: directory.name.clone(),
            path: Some(directory.path.clone()),
            language: None,
            confidence: 1000,
            source: "structure".to_string(),
            metadata: std::collections::BTreeMap::new(),
        });
    }
    for file in &map.files {
        let mut metadata = std::collections::BTreeMap::new();
        metadata.insert(
            "role".to_string(),
            format!("{:?}", file.role).to_ascii_lowercase(),
        );
        metadata.insert("generated".to_string(), file.generated.to_string());
        nodes.push(GraphNode {
            id: file.id.clone(),
            kind: GraphNodeKind::File,
            label: file.name.clone(),
            path: Some(file.path.clone()),
            language: file.language.clone(),
            confidence: 1000,
            source: "structure".to_string(),
            metadata,
        });
    }
    for class in &map.classes {
        nodes.push(GraphNode {
            id: class.id.to_string(),
            kind: GraphNodeKind::Class,
            label: class.name.to_string(),
            path: Some(class.file_path.to_string()),
            language: Some(class.language.to_string()),
            confidence: 1000,
            source: "code".to_string(),
            metadata: std::collections::BTreeMap::new(),
        });
    }
    for function in &map.functions {
        nodes.push(GraphNode {
            id: function.id.to_string(),
            kind: GraphNodeKind::Function,
            label: function.name.to_string(),
            path: Some(function.file_path.to_string()),
            language: Some(function.language.to_string()),
            confidence: 1000,
            source: "code".to_string(),
            metadata: std::collections::BTreeMap::new(),
        });
    }
    for surface in &map.surfaces {
        let mut metadata = surface.metadata.clone();
        metadata.insert("surface_kind".to_string(), surface.kind.label().to_string());
        nodes.push(GraphNode {
            id: surface.id.to_string(),
            kind: graph_node_kind_from_surface(surface.kind),
            label: surface.name.to_string(),
            path: Some(surface.file_path.to_string()),
            language: Some(surface.language.to_string()),
            confidence: 850,
            source: "surface-flow".to_string(),
            metadata,
        });
    }
    for doc in &map.docs {
        let mut metadata = std::collections::BTreeMap::new();
        metadata.insert("doc_type".to_string(), doc.doc_type.clone());
        nodes.push(GraphNode {
            id: doc.id.clone(),
            kind: GraphNodeKind::Doc,
            label: doc.title.clone(),
            path: Some(doc.path.clone()),
            language: None,
            confidence: 900,
            source: "docs".to_string(),
            metadata,
        });
    }
    for config in &map.configs {
        let mut metadata = std::collections::BTreeMap::new();
        metadata.insert("config_type".to_string(), config.config_type.clone());
        if let Some(value) = &config.value {
            metadata.insert("config_path".into(), value.config_path.clone());
            metadata.insert("value_hash".into(), value.value_hash.clone());
            metadata.insert("start_line".into(), value.start_line.to_string());
            metadata.insert("end_line".into(), value.end_line.to_string());
        }
        nodes.push(GraphNode {
            id: config.id.clone(),
            kind: GraphNodeKind::Config,
            label: config.value.as_ref().map_or_else(
                || config.config_type.clone(),
                |value| value.config_path.clone(),
            ),
            path: Some(config.path.clone()),
            language: None,
            confidence: 900,
            source: "config".to_string(),
            metadata,
        });
    }
    let node_materialization_ms = nodes_started.elapsed().as_millis();

    let annotation_started = Instant::now();
    let annotations = graph_annotations(map);
    let annotation_build_ms = annotation_started.elapsed().as_millis();
    let mut graph = NormalizedGraph {
        nodes,
        edges: map.edges.clone(),
        annotations,
    };
    let sort_started = Instant::now();
    graph.sort();
    let sort_ms = sort_started.elapsed().as_millis();
    (
        graph,
        GraphBuildProfile {
            node_materialization_ms,
            annotation_build_ms,
            sort_ms,
        },
    )
}

fn graph_node_kind_from_surface(kind: SurfaceKind) -> GraphNodeKind {
    match kind {
        SurfaceKind::BehaviorTestSurface => GraphNodeKind::BehaviorTestSurface,
        SurfaceKind::CliSurface => GraphNodeKind::CliSurface,
        SurfaceKind::CredentialOperation => GraphNodeKind::CredentialOperation,
        SurfaceKind::JobSurface => GraphNodeKind::JobSurface,
        SurfaceKind::MiddlewareInstallation => GraphNodeKind::MiddlewareInstallation,
        SurfaceKind::ProxySurface => GraphNodeKind::ProxySurface,
        SurfaceKind::QueueSurface => GraphNodeKind::QueueSurface,
        SurfaceKind::RouteSurface => GraphNodeKind::RouteSurface,
        SurfaceKind::WebhookSurface => GraphNodeKind::WebhookSurface,
        SurfaceKind::WorkerSurface => GraphNodeKind::WorkerSurface,
    }
}
