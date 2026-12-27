//! The module-level binding node.

use serde::{Deserialize, Serialize};

use crate::common::SourceRange;
use crate::{NodeId, NodeKind};

mod accessors;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GlobalVariable {
    id: NodeId,
    name: Box<str>,
    /// Optional because dynamically-typed languages (Python, JS)
    /// often have globals without type annotations.
    type_str: Option<Box<str>>,
    source_range: SourceRange,
}

impl GlobalVariable {
    pub fn new(
        repo: &str,
        file_path: &str,
        name: &str,
        type_str: Option<&str>,
        source_range: SourceRange,
    ) -> Result<Self, GlobalVariableConstructionError> {
        if name.is_empty() {
            return Err(GlobalVariableConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(GlobalVariableConstructionError::EmptyFilePath);
        }
        let id = NodeId::new(NodeKind::GlobalVariable, repo, file_path, name)
            .map_err(GlobalVariableConstructionError::Id)?;
        Ok(GlobalVariable {
            id,
            name: name.into(),
            type_str: type_str.map(Into::into),
            source_range,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalVariableConstructionError {
    EmptyName,
    EmptyFilePath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for GlobalVariableConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("GlobalVariable: name must not be empty"),
            Self::EmptyFilePath => f.write_str("GlobalVariable: file_path must not be empty"),
            Self::Id(e) => {
                write!(f, "GlobalVariable: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for GlobalVariableConstructionError {}
