//! Symbols in the scope of a change.

use super::*;

pub(super) fn relation_view<F>(
    map: &RepositoryMap,
    target: &str,
    relation: &str,
    predicate: F,
) -> GraphRelationView
where
    F: Fn(&EdgeKind, &str, &str, &str) -> bool,
{
    let seed = resolved_target_id(map, target).unwrap_or_else(|| target.to_string());
    let mut items = map
        .edges
        .iter()
        .filter(|edge| predicate(&edge.kind, &edge.from, &edge.to, &seed))
        .filter_map(|edge| {
            let related = if edge.from == seed {
                &edge.to
            } else {
                &edge.from
            };
            relation_item(map, related, edge_kind_label(&edge.kind), edge.confidence)
        })
        .collect::<Vec<_>>();
    items.sort();
    items.dedup();
    GraphRelationView {
        target: target.to_string(),
        relation: relation.to_string(),
        items,
    }
}

pub(super) fn relation_item(
    map: &RepositoryMap,
    target_id: &str,
    relation: &str,
    confidence: u16,
) -> Option<GraphRelationItem> {
    let node = map.graph.nodes.iter().find(|node| node.id == target_id)?;
    Some(GraphRelationItem {
        id: node.id.clone(),
        kind: graph_kind(node),
        display: node.path.clone().unwrap_or_else(|| node.label.clone()),
        relation: relation.to_string(),
        confidence,
    })
}

pub(super) fn relation_strings(view: GraphRelationView) -> Vec<String> {
    view.items.into_iter().map(|item| item.display).collect()
}

pub(super) fn limited_items(
    mut items: Vec<GraphRelationItem>,
    limit: usize,
) -> Vec<GraphRelationItem> {
    items.truncate(limit);
    items
}
