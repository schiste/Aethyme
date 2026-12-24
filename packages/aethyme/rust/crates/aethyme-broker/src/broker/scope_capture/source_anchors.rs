//! Locating the source lines a task context points at.

use super::*;

fn source_location(store: &ReadOnlyGraphStore, id: &str) -> Option<TaskSourceLocation> {
    let (symbol, path, line) = match store.get_node(id).ok().flatten()? {
        StoredNode::Function(node) => (node.qualified_name, node.file_path, node.line),
        StoredNode::Class(node) => (node.qualified_name, node.file_path, node.line),
        _ => return None,
    };
    Some(TaskSourceLocation {
        symbol: symbol.to_string(),
        path: path.to_string(),
        line,
    })
}

pub(super) fn source_anchor(store: &ReadOnlyGraphStore, id: &str) -> Option<TaskSourceAnchor> {
    let source = source_location(store, id)?;
    let callers = store
        .relation_view(id, GraphRelation::Callers)
        .ok()
        .into_iter()
        .flat_map(|view| view.items)
        .filter_map(|caller| source_location(store, &caller.node.id))
        .take(2)
        .collect();
    Some(TaskSourceAnchor { source, callers })
}
