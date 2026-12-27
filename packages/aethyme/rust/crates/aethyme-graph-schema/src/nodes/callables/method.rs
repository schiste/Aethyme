//! The bound-method node.

use serde::{Deserialize, Serialize};

use super::ParameterSignature;
use crate::common::{SourceRange, Visibility};
use crate::{NodeId, NodeKind};

mod accessors;
mod callable_impl;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Method {
    id: NodeId,
    name: Box<str>,
    signature: Box<str>,
    parameters: Vec<ParameterSignature>,
    return_type: Option<Box<str>>,
    source_range: SourceRange,
    visibility: Visibility,
    /// The enclosing type's NodeId (a Class, Struct, Trait,
    /// Interface, or Enum).
    receiver_type: NodeId,
    is_static: bool,
    is_virtual: bool,
}

impl Method {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        repo: &str,
        file_path: &str,
        name: &str,
        signature: &str,
        parameters: Vec<ParameterSignature>,
        return_type: Option<&str>,
        source_range: SourceRange,
        visibility: Visibility,
        receiver_type: NodeId,
        is_static: bool,
        is_virtual: bool,
    ) -> Result<Self, MethodConstructionError> {
        if name.is_empty() {
            return Err(MethodConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(MethodConstructionError::EmptyFilePath);
        }
        // Fold the receiver_type's hash suffix into the symbol name
        // before NodeId hashing. Without this, two methods with the
        // same name on different classes/structs/traits in the same
        // file (e.g. `__init__` on multiple classes, `new` on
        // multiple structs) would produce identical NodeIds, which
        // would be a correctness bug: the methods ARE distinct
        // nodes. The receiver's hash suffix is a stable component
        // of its NodeId, so it adds no instability the receiver
        // didn't already have.
        let symbol_name = format!("{name}#receiver:{}", receiver_type.hash_suffix(),);
        let id = NodeId::new(NodeKind::Method, repo, file_path, &symbol_name)
            .map_err(MethodConstructionError::Id)?;
        Ok(Method {
            id,
            name: name.into(),
            signature: signature.into(),
            parameters,
            return_type: return_type.map(Into::into),
            source_range,
            visibility,
            receiver_type,
            is_static,
            is_virtual,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MethodConstructionError {
    EmptyName,
    EmptyFilePath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for MethodConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Method: name must not be empty"),
            Self::EmptyFilePath => f.write_str("Method: file_path must not be empty"),
            Self::Id(e) => write!(f, "Method: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for MethodConstructionError {}
