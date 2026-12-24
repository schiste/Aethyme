//! What a node is shown as.

use super::*;

pub(in crate::store::redb::graph_store) fn symbol_lookup_from_node(
    node: StoredNode,
) -> Option<SymbolLookup> {
    match node {
        StoredNode::Function(function) => Some(SymbolLookup {
            id: function.id.to_string(),
            kind: StoredNodeKind::Function,
            name: function.name.to_string(),
            path: function.file_path.to_string(),
            line: function.line,
            signature: function.signature.to_string(),
            language: function.language.to_string(),
            area_id: function.area_id.map(|id| id.to_string()),
        }),
        StoredNode::Class(class) => Some(SymbolLookup {
            id: class.id.to_string(),
            kind: StoredNodeKind::Class,
            name: class.name.to_string(),
            path: class.file_path.to_string(),
            line: class.line,
            signature: class.signature.to_string(),
            language: class.language.to_string(),
            area_id: class.area_id.map(|id| id.to_string()),
        }),
        StoredNode::Surface(surface) => Some(SymbolLookup {
            id: surface.id.to_string(),
            kind: stored_kind_from_surface_kind(surface.kind),
            name: surface.name.to_string(),
            path: surface.file_path.to_string(),
            line: surface.line,
            signature: surface.detail.to_string(),
            language: surface.language.to_string(),
            area_id: surface.area_id.map(|id| id.to_string()),
        }),
        _ => None,
    }
}

pub(in crate::store::redb::graph_store) fn node_display_from_node(node: StoredNode) -> NodeDisplay {
    match node {
        StoredNode::Repository(node) => NodeDisplay {
            id: node.id,
            kind: StoredNodeKind::Repository,
            display: node.name.clone(),
            name: node.name,
            path: Some(node.root_path),
            language: None,
            area_id: None,
        },
        StoredNode::Directory(node) => NodeDisplay {
            id: node.id,
            kind: StoredNodeKind::Directory,
            display: node.path.clone(),
            name: node.name,
            path: Some(node.path),
            language: None,
            area_id: node.area_id,
        },
        StoredNode::File(node) => NodeDisplay {
            id: node.id,
            kind: StoredNodeKind::File,
            display: node.path.clone(),
            name: node.name,
            path: Some(node.path),
            language: node.language,
            area_id: node.area_id,
        },
        StoredNode::Area(node) => NodeDisplay {
            id: node.id,
            kind: StoredNodeKind::Area,
            display: node.path_prefix.clone(),
            name: node.name,
            path: Some(node.path_prefix),
            language: None,
            area_id: None,
        },
        StoredNode::Function(node) => NodeDisplay {
            id: node.id.to_string(),
            kind: StoredNodeKind::Function,
            display: node.qualified_name.to_string(),
            name: node.name.to_string(),
            path: Some(node.file_path.to_string()),
            language: Some(node.language.to_string()),
            area_id: node.area_id.map(|id| id.to_string()),
        },
        StoredNode::Class(node) => NodeDisplay {
            id: node.id.to_string(),
            kind: StoredNodeKind::Class,
            display: node.qualified_name.to_string(),
            name: node.name.to_string(),
            path: Some(node.file_path.to_string()),
            language: Some(node.language.to_string()),
            area_id: node.area_id.map(|id| id.to_string()),
        },
        StoredNode::Doc(node) => NodeDisplay {
            id: node.id,
            kind: StoredNodeKind::Doc,
            display: node.path.clone(),
            name: node.title,
            path: Some(node.path),
            language: None,
            area_id: node.area_id,
        },
        StoredNode::Config(node) => NodeDisplay {
            id: node.id,
            kind: StoredNodeKind::Config,
            display: node.path.clone(),
            name: node
                .value
                .map_or(node.config_type, |value| value.config_path),
            path: Some(node.path),
            language: None,
            area_id: node.area_id,
        },
        StoredNode::Surface(node) => NodeDisplay {
            id: node.id.to_string(),
            kind: stored_kind_from_surface_kind(node.kind),
            display: node.display(),
            name: node.name.to_string(),
            path: Some(node.file_path.to_string()),
            language: Some(node.language.to_string()),
            area_id: node.area_id.map(|id| id.to_string()),
        },
        StoredNode::Unresolved(node) => NodeDisplay {
            id: node.id.to_string(),
            kind: StoredNodeKind::Unresolved,
            display: format!("{}::{}", node.file_path, node.name),
            name: node.name.to_string(),
            path: Some(node.file_path.to_string()),
            language: Some(node.language.to_string()),
            area_id: node.area_id.map(|id| id.to_string()),
        },
    }
}

pub(in crate::store::redb::graph_store) fn display_from_id_in_txn(
    txn: &ReadTransaction,
    id: &str,
) -> Result<Option<NodeDisplay>, GraphStoreError> {
    Ok(get_node_in_txn(txn, id)?.map(node_display_from_node))
}
