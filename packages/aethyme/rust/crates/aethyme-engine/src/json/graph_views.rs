//! Blast radius and activation.

use super::*;

pub fn graph_node_view(view: &GraphNodeView) -> String {
    format!(
        "{{\"id\":{},\"kind\":{},\"label\":{},\"path\":{},\"language\":{},\"source\":{},\"confidence\":{},\"area\":{},\"annotations\":{}}}",
        string(&view.id),
        string(&view.kind),
        string(&view.label),
        view.path
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        view.language
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        string(&view.source),
        view.confidence,
        view.area
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        string_array(&view.annotations),
    )
}

pub fn graph_relation(view: &GraphRelationView) -> String {
    format!(
        "{{\"target\":{},\"relation\":{},\"items\":[{}]}}",
        string(&view.target),
        string(&view.relation),
        view.items
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub fn graph_expand_view(view: &GraphExpandView) -> String {
    format!(
        "{{\"target\":{},\"parents\":[{}],\"children\":[{}],\"callers\":[{}],\"callees\":[{}],\"docs\":[{}],\"configs\":[{}],\"risks\":{}}}",
        graph_node_view(&view.target),
        view.parents
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(","),
        view.children
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(","),
        view.callers
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(","),
        view.callees
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(","),
        view.docs
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(","),
        view.configs
            .iter()
            .map(graph_relation_item)
            .collect::<Vec<_>>()
            .join(","),
        string_array(&view.risks),
    )
}

fn graph_relation_item(item: &GraphRelationItem) -> String {
    format!(
        "{{\"id\":{},\"kind\":{},\"display\":{},\"relation\":{},\"confidence\":{}}}",
        string(&item.id),
        string(&item.kind),
        string(&item.display),
        string(&item.relation),
        item.confidence,
    )
}
