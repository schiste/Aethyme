//! The parameter node.

use serde::{Deserialize, Serialize};

use crate::{NodeId, NodeKind};

mod accessors;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Parameter {
    id: NodeId,
    name: Box<str>,
    type_str: Option<Box<str>>,
    position: u16,
    enclosing_callable_id: NodeId,
}

impl Parameter {
    pub fn new(
        repo: &str,
        file_path: &str,
        name: &str,
        type_str: Option<&str>,
        position: u16,
        enclosing_callable_id: NodeId,
    ) -> Result<Self, ParameterConstructionError> {
        if name.is_empty() {
            return Err(ParameterConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(ParameterConstructionError::EmptyFilePath);
        }
        // Per-callable parameter names disambiguate inside the file;
        // mangle the symbol name with the callable's hash suffix to
        // ensure cross-callable uniqueness within the same file.
        let symbol = format!(
            "{}#{}:{name}",
            enclosing_callable_id.kind().name(),
            enclosing_callable_id.hash_suffix(),
        );
        let id = NodeId::new(NodeKind::Parameter, repo, file_path, &symbol)
            .map_err(ParameterConstructionError::Id)?;
        Ok(Parameter {
            id,
            name: name.into(),
            type_str: type_str.map(Into::into),
            position,
            enclosing_callable_id,
        })
    }

    pub fn id(&self) -> &NodeId {
        &self.id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterConstructionError {
    EmptyName,
    EmptyFilePath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for ParameterConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Parameter: name must not be empty"),
            Self::EmptyFilePath => f.write_str("Parameter: file_path must not be empty"),
            Self::Id(e) => {
                write!(f, "Parameter: ID construction failed: {e}")
            }
        }
    }
}

impl std::error::Error for ParameterConstructionError {}
