//! Blast radius and activation.

use super::*;

pub fn repository_map(map: &RepositoryMap) -> String {
    format!(
        "{{\"snapshot\":{},\"signals\":{},\"areas\":[{}],\"directories\":[{}],\"files\":[{}],\"classes\":[{}],\"functions\":[{}],\"docs\":[{}],\"configs\":[{}],\"symbols\":[{}],\"edges\":[{}],\"risk_flags\":[{}],\"graph\":{{\"nodes\":[{}],\"edges\":[{}],\"annotations\":[{}]}}}}",
        repo_snapshot(&map.snapshot),
        graph_signals(&crate::graph::signals::evaluate_graph_signals(map)),
        map.areas.iter().map(area).collect::<Vec<_>>().join(","),
        map.directories
            .iter()
            .map(directory)
            .collect::<Vec<_>>()
            .join(","),
        map.files.iter().map(file).collect::<Vec<_>>().join(","),
        map.classes.iter().map(class).collect::<Vec<_>>().join(","),
        map.functions
            .iter()
            .map(function)
            .collect::<Vec<_>>()
            .join(","),
        map.docs.iter().map(doc).collect::<Vec<_>>().join(","),
        map.configs.iter().map(config).collect::<Vec<_>>().join(","),
        map.symbols.iter().map(symbol).collect::<Vec<_>>().join(","),
        map.edges.iter().map(edge).collect::<Vec<_>>().join(","),
        map.risk_flags
            .iter()
            .map(risk_flag)
            .collect::<Vec<_>>()
            .join(","),
        map.graph
            .nodes
            .iter()
            .map(graph_node_record)
            .collect::<Vec<_>>()
            .join(","),
        map.graph
            .edges
            .iter()
            .map(edge)
            .collect::<Vec<_>>()
            .join(","),
        map.graph
            .annotations
            .iter()
            .map(annotation)
            .collect::<Vec<_>>()
            .join(","),
    )
}
