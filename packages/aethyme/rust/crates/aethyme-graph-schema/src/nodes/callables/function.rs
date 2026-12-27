//! The free-function node.

use serde::{Deserialize, Serialize};

use super::ParameterSignature;
use crate::common::{SourceRange, Visibility};
use crate::{NodeId, NodeKind};

mod callable_impl;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Function {
    id: NodeId,
    name: Box<str>,
    signature: Box<str>,
    parameters: Vec<ParameterSignature>,
    return_type: Option<Box<str>>,
    source_range: SourceRange,
    visibility: Visibility,
    is_top_level: bool,
}

impl Function {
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
        is_top_level: bool,
    ) -> Result<Self, FunctionConstructionError> {
        if name.is_empty() {
            return Err(FunctionConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(FunctionConstructionError::EmptyFilePath);
        }
        let id = NodeId::new(NodeKind::Function, repo, file_path, name)
            .map_err(FunctionConstructionError::Id)?;
        Ok(Function {
            id,
            name: name.into(),
            signature: signature.into(),
            parameters,
            return_type: return_type.map(Into::into),
            source_range,
            visibility,
            is_top_level,
        })
    }

    pub fn is_top_level(&self) -> bool {
        self.is_top_level
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FunctionConstructionError {
    EmptyName,
    EmptyFilePath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for FunctionConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Function: name must not be empty"),
            Self::EmptyFilePath => f.write_str("Function: file_path must not be empty"),
            Self::Id(e) => write!(f, "Function: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for FunctionConstructionError {}
