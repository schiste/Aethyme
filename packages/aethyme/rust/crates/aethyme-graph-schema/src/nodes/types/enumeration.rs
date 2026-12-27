//! The enum node and its inline variants.

use serde::{Deserialize, Serialize};

use crate::common::{SourceRange, Visibility};
use crate::{NodeId, NodeKind};

mod accessors;

/// One variant of an enum. Variants are inline (per schema doc §3.3
/// "variants are inline; not a separate kind").
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EnumVariant {
    pub name: Box<str>,
    /// Optional discriminant or payload representation as source
    /// text. Kept as a string because variant payloads are arbitrary
    /// expressions in most languages.
    pub payload: Option<Box<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Enum {
    id: NodeId,
    name: Box<str>,
    variants: Vec<EnumVariant>,
    source_range: SourceRange,
    visibility: Visibility,
}

impl Enum {
    pub fn new(
        repo: &str,
        file_path: &str,
        name: &str,
        variants: Vec<EnumVariant>,
        source_range: SourceRange,
        visibility: Visibility,
    ) -> Result<Self, EnumConstructionError> {
        if name.is_empty() {
            return Err(EnumConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(EnumConstructionError::EmptyFilePath);
        }
        let id = NodeId::new(NodeKind::Enum, repo, file_path, name)
            .map_err(EnumConstructionError::Id)?;
        Ok(Enum {
            id,
            name: name.into(),
            variants,
            source_range,
            visibility,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnumConstructionError {
    EmptyName,
    EmptyFilePath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for EnumConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Enum: name must not be empty"),
            Self::EmptyFilePath => f.write_str("Enum: file_path must not be empty"),
            Self::Id(e) => write!(f, "Enum: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for EnumConstructionError {}
