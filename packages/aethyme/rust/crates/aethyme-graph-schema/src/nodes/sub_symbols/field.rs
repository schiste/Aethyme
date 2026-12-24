//! The field node.

use serde::{Deserialize, Serialize};

use crate::common::Visibility;
use crate::{NodeId, NodeKind};

mod accessors;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Field {
    id: NodeId,
    name: Box<str>,
    type_str: Box<str>,
    enclosing_type_id: NodeId,
    visibility: Visibility,
}

impl Field {
    pub fn new(
        repo: &str,
        file_path: &str,
        name: &str,
        type_str: &str,
        enclosing_type_id: NodeId,
        visibility: Visibility,
    ) -> Result<Self, FieldConstructionError> {
        if name.is_empty() {
            return Err(FieldConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(FieldConstructionError::EmptyFilePath);
        }
        if type_str.is_empty() {
            return Err(FieldConstructionError::EmptyType);
        }
        let id = NodeId::new(NodeKind::Field, repo, file_path, name)
            .map_err(FieldConstructionError::Id)?;
        Ok(Field {
            id,
            name: name.into(),
            type_str: type_str.into(),
            enclosing_type_id,
            visibility,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldConstructionError {
    EmptyName,
    EmptyFilePath,
    EmptyType,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for FieldConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Field: name must not be empty"),
            Self::EmptyFilePath => f.write_str("Field: file_path must not be empty"),
            Self::EmptyType => f.write_str("Field: type_str must not be empty"),
            Self::Id(e) => write!(f, "Field: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for FieldConstructionError {}
