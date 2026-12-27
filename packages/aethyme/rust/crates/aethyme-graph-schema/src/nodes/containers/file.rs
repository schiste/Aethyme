//! The source file node.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

mod accessors;

/// A source code file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct File {
    id: NodeId,
    path: Box<str>,
    language: Box<str>,
    byte_size: u64,
    /// Content-addressed hash of the file's full contents. Used by
    /// indexers that need to detect identical-content files across
    /// paths. Format is a hex string; this layer doesn't constrain
    /// which hash algorithm produced it (BLAKE3 is recommended for
    /// consistency with NodeId).
    content_hash: Box<str>,
}

impl File {
    pub fn new(
        repo: &str,
        path: &str,
        language: &str,
        byte_size: u64,
        content_hash: &str,
    ) -> Result<Self, FileConstructionError> {
        if path.is_empty() {
            return Err(FileConstructionError::EmptyPath);
        }
        if language.is_empty() {
            return Err(FileConstructionError::EmptyLanguage);
        }
        if content_hash.is_empty() {
            return Err(FileConstructionError::EmptyContentHash);
        }
        let id = NodeId::new(NodeKind::File, repo, path, "").map_err(FileConstructionError::Id)?;
        Ok(File {
            id,
            path: path.into(),
            language: language.into(),
            byte_size,
            content_hash: content_hash.into(),
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileConstructionError {
    EmptyPath,
    EmptyLanguage,
    EmptyContentHash,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for FileConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPath => f.write_str("File: path must not be empty"),
            Self::EmptyLanguage => f.write_str("File: language must not be empty"),
            Self::EmptyContentHash => f.write_str("File: content_hash must not be empty"),
            Self::Id(e) => write!(f, "File: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for FileConstructionError {}
