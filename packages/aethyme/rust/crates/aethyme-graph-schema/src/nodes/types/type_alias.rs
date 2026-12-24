//! The type alias node.

use serde::{Deserialize, Serialize};

use crate::common::{SourceRange, Visibility};
use crate::{NodeId, NodeKind};

mod accessors;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TypeAlias {
    id: NodeId,
    name: Box<str>,
    target_type: Box<str>,
    source_range: SourceRange,
    visibility: Visibility,
}

impl TypeAlias {
    pub fn new(
        repo: &str,
        file_path: &str,
        name: &str,
        target_type: &str,
        source_range: SourceRange,
        visibility: Visibility,
    ) -> Result<Self, TypeAliasConstructionError> {
        if name.is_empty() {
            return Err(TypeAliasConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(TypeAliasConstructionError::EmptyFilePath);
        }
        if target_type.is_empty() {
            return Err(TypeAliasConstructionError::EmptyTargetType);
        }
        let id = NodeId::new(NodeKind::TypeAlias, repo, file_path, name)
            .map_err(TypeAliasConstructionError::Id)?;
        Ok(TypeAlias {
            id,
            name: name.into(),
            target_type: target_type.into(),
            source_range,
            visibility,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeAliasConstructionError {
    EmptyName,
    EmptyFilePath,
    EmptyTargetType,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for TypeAliasConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("TypeAlias: name must not be empty"),
            Self::EmptyFilePath => f.write_str("TypeAlias: file_path must not be empty"),
            Self::EmptyTargetType => f.write_str("TypeAlias: target_type must not be empty"),
            Self::Id(e) => {
                write!(f, "TypeAlias: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for TypeAliasConstructionError {}
