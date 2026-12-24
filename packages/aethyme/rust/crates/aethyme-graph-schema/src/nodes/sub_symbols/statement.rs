//! The statement node.

use serde::{Deserialize, Serialize};

use crate::common::SourceRange;
use crate::{NodeId, NodeKind};

mod accessors;

/// A statement inside a function/method body. Top-level AST
/// statements only (direct children of the body). Tier-2
/// materialization — see schema doc §3.4.
///
/// Symbol-name component of the NodeId is synthesized from
/// `(enclosing_callable_id, position_in_body, kind_tag)` because
/// statements don't have inherent names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Statement {
    id: NodeId,
    source_range: SourceRange,
    /// Statement kind from the parser: "assign", "if", "return",
    /// "for", "while", etc. Language-specific values are admitted
    /// (e.g., Python's "with"); the canonical English-snake_case
    /// names are conventional but not enforced.
    kind_tag: Box<str>,
    enclosing_callable_id: NodeId,
    /// Zero-based position of this statement within the enclosing
    /// callable's body. Used for ID synthesis and ordering.
    position_in_body: u32,
}

impl Statement {
    pub fn new(
        repo: &str,
        file_path: &str,
        kind_tag: &str,
        source_range: SourceRange,
        enclosing_callable_id: NodeId,
        position_in_body: u32,
    ) -> Result<Self, StatementConstructionError> {
        if file_path.is_empty() {
            return Err(StatementConstructionError::EmptyFilePath);
        }
        if kind_tag.is_empty() {
            return Err(StatementConstructionError::EmptyKindTag);
        }
        let symbol = format!(
            "{}#{}:stmt{position_in_body}:{kind_tag}",
            enclosing_callable_id.kind().name(),
            enclosing_callable_id.hash_suffix(),
        );
        let id = NodeId::new(NodeKind::Statement, repo, file_path, &symbol)
            .map_err(StatementConstructionError::Id)?;
        Ok(Statement {
            id,
            source_range,
            kind_tag: kind_tag.into(),
            enclosing_callable_id,
            position_in_body,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatementConstructionError {
    EmptyFilePath,
    EmptyKindTag,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for StatementConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("Statement: file_path must not be empty"),
            Self::EmptyKindTag => f.write_str("Statement: kind_tag must not be empty"),
            Self::Id(e) => {
                write!(f, "Statement: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for StatementConstructionError {}
