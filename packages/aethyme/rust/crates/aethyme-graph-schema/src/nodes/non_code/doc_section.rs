//! The document section node.

use serde::{Deserialize, Serialize};

use crate::common::SourceRange;
use crate::{NodeId, NodeKind};

mod accessors;

/// A heading-bounded section of a structured non-code file
/// (markdown, RST, asciidoc, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocSection {
    id: NodeId,
    enclosing_non_code_file_id: NodeId,
    heading: Box<str>,
    source_range: SourceRange,
}

impl DocSection {
    pub fn new(
        repo: &str,
        file_path: &str,
        heading: &str,
        source_range: SourceRange,
        enclosing_non_code_file_id: NodeId,
    ) -> Result<Self, DocSectionConstructionError> {
        if file_path.is_empty() {
            return Err(DocSectionConstructionError::EmptyFilePath);
        }
        if heading.is_empty() {
            return Err(DocSectionConstructionError::EmptyHeading);
        }
        // Synthesize the symbol name from the enclosing file's hash
        // suffix + start line so two sections with the same heading
        // in the same doc get distinct IDs.
        let symbol = format!(
            "section#{}:{}:{}",
            enclosing_non_code_file_id.hash_suffix(),
            source_range.start_line(),
            heading,
        );
        let id = NodeId::new(NodeKind::DocSection, repo, file_path, &symbol)
            .map_err(DocSectionConstructionError::Id)?;
        Ok(DocSection {
            id,
            enclosing_non_code_file_id,
            heading: heading.into(),
            source_range,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocSectionConstructionError {
    EmptyFilePath,
    EmptyHeading,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for DocSectionConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("DocSection: file_path must not be empty"),
            Self::EmptyHeading => f.write_str("DocSection: heading must not be empty"),
            Self::Id(e) => {
                write!(f, "DocSection: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for DocSectionConstructionError {}
