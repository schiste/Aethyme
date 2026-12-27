//! Blast radius and activation.

use super::*;

pub(super) fn symbol(symbol: &Symbol) -> String {
    format!(
        "{{\"id\":{},\"name\":{},\"kind\":{},\"file\":{},\"line\":{},\"signature\":{},\"language\":{},\"area\":{}}}",
        string(&symbol.id),
        string(&symbol.name),
        string(symbol_kind(&symbol.kind)),
        string(&symbol.file),
        symbol.line,
        string(&symbol.signature),
        symbol
            .language
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        symbol
            .area
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string())
    )
}

pub(super) fn edge(edge: &Edge) -> String {
    format!(
        "{{\"from\":{},\"to\":{},\"kind\":{},\"confidence\":{},\"source\":{}}}",
        string(&edge.from),
        string(&edge.to),
        string(edge_kind(&edge.kind)),
        edge.confidence,
        string(&edge.source)
    )
}

pub(super) fn graph_node_record(node: &GraphNode) -> String {
    format!(
        "{{\"id\":{},\"kind\":{},\"label\":{},\"path\":{},\"language\":{},\"confidence\":{},\"source\":{}}}",
        string(&node.id),
        string(graph_node_kind(&node.kind)),
        string(&node.label),
        node.path
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        node.language
            .as_deref()
            .map(string)
            .unwrap_or_else(|| "null".to_string()),
        node.confidence,
        string(&node.source)
    )
}

pub(super) fn annotation(annotation: &GraphAnnotation) -> String {
    format!(
        "{{\"target_id\":{},\"kind\":{},\"value\":{},\"confidence\":{},\"source\":{},\"reason\":{}}}",
        string(&annotation.target_id),
        string(&annotation.kind),
        string(&annotation.value),
        annotation.confidence,
        string(&annotation.source),
        string(&annotation.reason)
    )
}
