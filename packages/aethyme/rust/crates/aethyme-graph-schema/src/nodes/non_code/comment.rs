//! The tagged comment node.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

mod accessors;
mod tag;

pub use tag::{ALL_COMMENT_TAGS, CommentTag};

/// An inline source comment carrying a recognized tag.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Comment {
    id: NodeId,
    /// Optional: comments inside function bodies attach to the
    /// enclosing statement. Comments at module top level have no
    /// enclosing statement.
    target_statement_id: Option<NodeId>,
    start_line: u32,
    tag: CommentTag,
    text_hash: Box<str>,
}

impl Comment {
    pub fn new(
        repo: &str,
        file_path: &str,
        start_line: u32,
        tag: CommentTag,
        text_hash: &str,
        target_statement_id: Option<NodeId>,
    ) -> Result<Self, CommentConstructionError> {
        if file_path.is_empty() {
            return Err(CommentConstructionError::EmptyFilePath);
        }
        if start_line == 0 {
            return Err(CommentConstructionError::StartLineZero);
        }
        if text_hash.is_empty() {
            return Err(CommentConstructionError::EmptyTextHash);
        }
        let symbol = format!("comment#{}:{start_line}:{}", tag.name(), text_hash);
        let id = NodeId::new(NodeKind::Comment, repo, file_path, &symbol)
            .map_err(CommentConstructionError::Id)?;
        Ok(Comment {
            id,
            target_statement_id,
            start_line,
            tag,
            text_hash: text_hash.into(),
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommentConstructionError {
    EmptyFilePath,
    StartLineZero,
    EmptyTextHash,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for CommentConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyFilePath => f.write_str("Comment: file_path must not be empty"),
            Self::StartLineZero => f.write_str("Comment: start_line must be >= 1"),
            Self::EmptyTextHash => f.write_str("Comment: text_hash must not be empty"),
            Self::Id(e) => write!(f, "Comment: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for CommentConstructionError {}
