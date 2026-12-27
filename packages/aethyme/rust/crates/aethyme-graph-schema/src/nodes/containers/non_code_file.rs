//! The non-code file node and its format.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

mod accessors;

/// Recognized formats for [`NonCodeFile`]. The `Other` escape hatch
/// covers any format we don't enumerate, with the carrier string
/// for downstream-typed parsers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NonCodeFormat {
    Markdown,
    Yaml,
    Json,
    Toml,
    Plain,
    Other(Box<str>),
}

/// A non-code file (Markdown, YAML, JSON, TOML, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NonCodeFile {
    id: NodeId,
    path: Box<str>,
    format: NonCodeFormat,
}

impl NonCodeFile {
    pub fn new(
        repo: &str,
        path: &str,
        format: NonCodeFormat,
    ) -> Result<Self, NonCodeFileConstructionError> {
        if path.is_empty() {
            return Err(NonCodeFileConstructionError::EmptyPath);
        }
        let id = NodeId::new(NodeKind::NonCodeFile, repo, path, "")
            .map_err(NonCodeFileConstructionError::Id)?;
        Ok(NonCodeFile {
            id,
            path: path.into(),
            format,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NonCodeFileConstructionError {
    EmptyPath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for NonCodeFileConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPath => f.write_str("NonCodeFile: path must not be empty"),
            Self::Id(e) => {
                write!(f, "NonCodeFile: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for NonCodeFileConstructionError {}
