//! Path classification.

use super::*;

pub fn overview_dependencies(map: &RepositoryMap, overview: &RepoOverview) -> Vec<DependencyEdge> {
    let mut edges = Vec::new();
    let focus = overview
        .code_areas
        .iter()
        .chain(overview.entrypoints.iter())
        .chain(overview.representative_code_files.iter())
        .cloned()
        .collect::<Vec<_>>();

    for focus_item in focus {
        for source_id in map.matching_target_ids(&focus_item) {
            for edge in &map.edges {
                if edge.from != source_id {
                    continue;
                }
                if !matches!(
                    edge.kind,
                    EdgeKind::Contains
                        | EdgeKind::Defines
                        | EdgeKind::EntrypointFor
                        | EdgeKind::Configures
                ) {
                    continue;
                }
                let target = map.display_for(&edge.to);
                if target.starts_with("doc:") || target.starts_with("repo:") {
                    continue;
                }
                edges.push(DependencyEdge {
                    from: map.display_for(&edge.from),
                    to: target,
                    kind: edge_kind_label(&edge.kind).to_string(),
                });
            }
        }
    }

    edges.sort();
    edges.dedup();
    edges.truncate(6);
    edges
}

pub fn overview_impact(_map: &RepositoryMap, overview: &RepoOverview) -> Vec<ImpactItem> {
    overview
        .entrypoints
        .iter()
        .take(2)
        .map(|entry| ImpactItem {
            symbol: entry.clone(),
            file: entry.clone(),
            reason: "entrypoint candidate".to_string(),
        })
        .collect()
}
