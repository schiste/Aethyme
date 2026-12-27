//! Symbols in the scope of a change.

use super::*;

pub fn node_view(map: &RepositoryMap, target: &str) -> Option<GraphNodeView> {
    let node = resolved_target_id(map, target)
        .and_then(|id| map.graph.nodes.iter().find(|node| node.id == id))?;
    let area = area_for_node(map, &node.id);
    let annotations = map
        .graph
        .annotations
        .iter()
        .filter(|annotation| annotation.target_id == node.id)
        .map(|annotation| format!("{}: {}", annotation.kind, annotation.value))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    Some(GraphNodeView {
        id: node.id.clone(),
        kind: graph_kind(node),
        label: node.label.clone(),
        path: node.path.clone(),
        language: node.language.clone(),
        source: node.source.clone(),
        confidence: node.confidence,
        area,
        annotations,
    })
}
