//! Building the graph.

use super::*;

pub(super) fn compatibility_area_edges(
    repo_id: &str,
    areas: &[AreaNode],
    directories: &[DirectoryNode],
    files: &[FileNode],
) -> Vec<Edge> {
    let mut edges = Vec::new();
    for area in areas {
        edges.push(Edge::new(
            repo_id,
            &area.id,
            EdgeKind::Contains,
            1000,
            "structure",
        ));
    }
    for directory in directories {
        if let Some(area_id) = &directory.area_id {
            edges.push(Edge::new(
                area_id,
                &directory.id,
                EdgeKind::Contains,
                1000,
                "structure",
            ));
            edges.push(Edge::new(
                &directory.id,
                area_id,
                EdgeKind::BelongsTo,
                1000,
                "structure",
            ));
        }
    }
    for file in files {
        if let Some(area_id) = &file.area_id {
            edges.push(Edge::new(
                &file.id,
                area_id,
                EdgeKind::BelongsTo,
                1000,
                "structure",
            ));
        }
    }
    edges
}

pub(super) fn compatibility_overlay_edges(docs: &[DocNode], configs: &[ConfigNode]) -> Vec<Edge> {
    let mut edges = Vec::with_capacity(docs.len() + configs.len());
    for doc in docs {
        edges.push(Edge::new(
            &doc.file_id,
            &doc.id,
            EdgeKind::Documents,
            900,
            "docs",
        ));
    }
    for config in configs.iter().filter(|config| config.value.is_none()) {
        edges.push(Edge::new(
            &config.file_id,
            &config.id,
            EdgeKind::Configures,
            900,
            "config",
        ));
        if let Some(area_id) = &config.area_id {
            edges.push(Edge::new(
                &config.id,
                area_id,
                EdgeKind::Configures,
                700,
                "config",
            ));
        }
    }
    edges
}
