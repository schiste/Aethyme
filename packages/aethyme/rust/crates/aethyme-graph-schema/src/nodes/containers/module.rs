//! The logical module node.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

mod accessors;

/// A logical module (Python package, TS module, PHP namespace).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Module {
    id: NodeId,
    path: Box<str>,
    name: Box<str>,
    language: Box<str>,
}

impl Module {
    pub fn new(
        repo: &str,
        path: &str,
        name: &str,
        language: &str,
    ) -> Result<Self, ModuleConstructionError> {
        if path.is_empty() {
            return Err(ModuleConstructionError::EmptyPath);
        }
        if name.is_empty() {
            return Err(ModuleConstructionError::EmptyName);
        }
        if language.is_empty() {
            return Err(ModuleConstructionError::EmptyLanguage);
        }
        let id =
            NodeId::new(NodeKind::Module, repo, path, name).map_err(ModuleConstructionError::Id)?;
        Ok(Module {
            id,
            path: path.into(),
            name: name.into(),
            language: language.into(),
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleConstructionError {
    EmptyPath,
    EmptyName,
    EmptyLanguage,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for ModuleConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyPath => f.write_str("Module: path must not be empty"),
            Self::EmptyName => f.write_str("Module: name must not be empty"),
            Self::EmptyLanguage => f.write_str("Module: language must not be empty"),
            Self::Id(e) => write!(f, "Module: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for ModuleConstructionError {}
