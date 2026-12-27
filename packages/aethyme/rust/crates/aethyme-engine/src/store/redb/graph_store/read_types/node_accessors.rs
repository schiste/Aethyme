//! Counting and merging symbol match signals.

use super::*;

impl StoredNode {
    pub fn id(&self) -> &str {
        match self {
            Self::Repository(node) => &node.id,
            Self::Directory(node) => &node.id,
            Self::File(node) => &node.id,
            Self::Area(node) => &node.id,
            Self::Function(node) => node.id.as_str(),
            Self::Class(node) => node.id.as_str(),
            Self::Doc(node) => &node.id,
            Self::Config(node) => &node.id,
            Self::Surface(node) => node.id.as_str(),
            Self::Unresolved(node) => node.id.as_str(),
        }
    }

    pub fn kind(&self) -> StoredNodeKind {
        match self {
            Self::Repository(_) => StoredNodeKind::Repository,
            Self::Directory(_) => StoredNodeKind::Directory,
            Self::File(_) => StoredNodeKind::File,
            Self::Area(_) => StoredNodeKind::Area,
            Self::Function(_) => StoredNodeKind::Function,
            Self::Class(_) => StoredNodeKind::Class,
            Self::Doc(_) => StoredNodeKind::Doc,
            Self::Config(_) => StoredNodeKind::Config,
            Self::Surface(node) => stored_kind_from_surface_kind(node.kind),
            Self::Unresolved(_) => StoredNodeKind::Unresolved,
        }
    }

    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Repository(node) => Some(&node.root_path),
            Self::Directory(node) => Some(&node.path),
            Self::File(node) => Some(&node.path),
            Self::Area(node) => Some(&node.path_prefix),
            Self::Function(node) => Some(node.file_path.as_str()),
            Self::Class(node) => Some(node.file_path.as_str()),
            Self::Doc(node) => Some(&node.path),
            Self::Config(node) => Some(&node.path),
            Self::Surface(node) => Some(node.file_path.as_str()),
            Self::Unresolved(node) => Some(node.file_path.as_str()),
        }
    }
}
