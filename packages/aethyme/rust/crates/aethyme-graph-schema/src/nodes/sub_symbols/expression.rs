//! The expression node.

use serde::{Deserialize, Serialize};

use crate::common::SourceRange;
use crate::{NodeId, NodeKind};

mod accessors;

/// An expression inside a statement. The schema's deepest first-class
/// kind. Tier-3 materialization.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Expression {
    id: NodeId,
    source_range: SourceRange,
    kind_tag: Box<str>,
    enclosing_statement_id: NodeId,
    position_in_statement: u32,
}

impl Expression {
    pub fn new(
        repo: &str,
        file_path: &str,
        kind_tag: &str,
        source_range: SourceRange,
        enclosing_statement_id: NodeId,
        position_in_statement: u32,
    ) -> Result<Self, ExpressionConstructionError> {
        if file_path.is_empty() {
            return Err(ExpressionConstructionError::EmptyFilePath);
        }
        if kind_tag.is_empty() {
            return Err(ExpressionConstructionError::EmptyKindTag);
        }
        let symbol = format!(
            "stmt#{}:expr{position_in_statement}:{kind_tag}",
            enclosing_statement_id.hash_suffix(),
        );
        let id = NodeId::new(NodeKind::Expression, repo, file_path, &symbol)
            .map_err(ExpressionConstructionError::Id)?;
        Ok(Expression {
            id,
            source_range,
            kind_tag: kind_tag.into(),
            enclosing_statement_id,
            position_in_statement,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpressionConstructionError {
    EmptyFilePath,
    EmptyKindTag,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for ExpressionConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("Expression: file_path must not be empty"),
            Self::EmptyKindTag => f.write_str("Expression: kind_tag must not be empty"),
            Self::Id(e) => {
                write!(f, "Expression: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for ExpressionConstructionError {}
