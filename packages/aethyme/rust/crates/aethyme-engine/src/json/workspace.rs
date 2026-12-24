//! Blast radius and activation.

use super::*;

fn cross_edge_kind(kind: &CrossEdgeKind) -> &'static str {
    match kind {
        CrossEdgeKind::DependsOn => "depends_on",
        CrossEdgeKind::SharedDependency => "shared_dependency",
        CrossEdgeKind::DirectReference => "direct_reference",
    }
}

fn cross_repo_edge(edge: &CrossRepoEdge) -> String {
    format!(
        "{{\"from_repo\":{},\"from_id\":{},\"to_repo\":{},\"to_id\":{},\"kind\":{},\"confidence\":{},\"evidence\":{}}}",
        string(&edge.from_repo),
        string(&edge.from_id),
        string(&edge.to_repo),
        string(&edge.to_id),
        string(cross_edge_kind(&edge.kind)),
        edge.confidence,
        string(&edge.evidence)
    )
}

fn shared_dependency(dep: &SharedDependency) -> String {
    format!(
        "{{\"name\":{},\"repos\":{},\"dep_type\":{}}}",
        string(&dep.name),
        string_array(&dep.repos),
        string(&dep.dep_type)
    )
}

pub fn workspace_graph(graph: &WorkspaceGraph) -> String {
    let repos_json: Vec<String> = graph
        .repos
        .iter()
        .map(|repo| {
            format!(
                "{{\"root\":{},\"name\":{},\"files\":{},\"functions\":{},\"classes\":{},\"external_deps\":{}}}",
                string(&repo.root),
                string(&repo.name),
                repo.map.files.len(),
                repo.map.functions.len(),
                repo.map.classes.len(),
                repo.external_deps.len(),
            )
        })
        .collect();
    format!(
        "{{\"repos\":[{}],\"cross_edges\":[{}],\"shared_dependencies\":[{}]}}",
        repos_json.join(","),
        graph
            .cross_edges
            .iter()
            .map(cross_repo_edge)
            .collect::<Vec<_>>()
            .join(","),
        graph
            .shared_dependencies
            .iter()
            .map(shared_dependency)
            .collect::<Vec<_>>()
            .join(","),
    )
}
