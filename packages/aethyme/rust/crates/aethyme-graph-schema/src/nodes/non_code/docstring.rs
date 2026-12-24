//! The docstring node.

use serde::{Deserialize, Serialize};

use crate::common::SourceRange;
use crate::{NodeId, NodeKind};

mod accessors;

/// A docstring attached to a callable / class / module. Distinct
/// from [`Comment`](crate::Comment): docstrings have a well-defined target
/// (the enclosing symbol), comments may or may not.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Docstring {
    id: NodeId,
    target_symbol_id: NodeId,
    source_range: SourceRange,
    /// Hash of the docstring text. The text body itself is NOT
    /// stored in this node — it's available via the indexed-reference
    /// store (per schema doc §3.5). This keeps the graph payload
    /// compact when many nodes have long docstrings.
    text_hash: Box<str>,
}

impl Docstring {
    pub fn new(
        repo: &str,
        file_path: &str,
        target_symbol_id: NodeId,
        source_range: SourceRange,
        text_hash: &str,
    ) -> Result<Self, DocstringConstructionError> {
        if file_path.is_empty() {
            return Err(DocstringConstructionError::EmptyFilePath);
        }
        if text_hash.is_empty() {
            return Err(DocstringConstructionError::EmptyTextHash);
        }
        // Docstring ID is keyed on target_symbol_id so the same
        // target always produces the same docstring NodeId.
        let symbol = format!("doc#{}", target_symbol_id.hash_suffix());
        let id = NodeId::new(NodeKind::Docstring, repo, file_path, &symbol)
            .map_err(DocstringConstructionError::Id)?;
        Ok(Docstring {
            id,
            target_symbol_id,
            source_range,
            text_hash: text_hash.into(),
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocstringConstructionError {
    EmptyFilePath,
    EmptyTextHash,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for DocstringConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("Docstring: file_path must not be empty"),
            Self::EmptyTextHash => f.write_str("Docstring: text_hash must not be empty"),
            Self::Id(e) => {
                write!(f, "Docstring: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for DocstringConstructionError {}
