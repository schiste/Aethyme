//! The directory node.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

/// A source directory.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Directory {
    id: NodeId,
    path: Box<str>,
}

impl Directory {
    pub fn new(repo: &str, path: &str) -> Result<Self, DirectoryConstructionError> {
        if path.is_empty() {
            return Err(DirectoryConstructionError::EmptyPath);
        }
        let id = NodeId::new(NodeKind::Directory, repo, path, "")
            .map_err(DirectoryConstructionError::Id)?;
        Ok(Directory {
            id,
            path: path.into(),
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryConstructionError {
    EmptyPath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for DirectoryConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPath => f.write_str("Directory: path must not be empty"),
            Self::Id(e) => write!(f, "Directory: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for DirectoryConstructionError {}
