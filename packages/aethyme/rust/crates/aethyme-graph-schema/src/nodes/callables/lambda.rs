//! The anonymous-function node.

use serde::{Deserialize, Serialize};

use super::ParameterSignature;
use crate::common::{SourceRange, Visibility};
use crate::{NodeId, NodeKind};

mod callable_impl;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lambda {
    id: NodeId,
    /// For lambdas assigned to a named variable, the variable name.
    /// For inline-passed lambdas, a synthetic positional anchor like
    /// "<anon@line:42>" — set by the indexer at parse time.
    name: Box<str>,
    signature: Box<str>,
    parameters: Vec<ParameterSignature>,
    return_type: Option<Box<str>>,
    source_range: SourceRange,
    visibility: Visibility,
    enclosing_callable_id: NodeId,
    /// Set when the lambda is assigned to a named variable
    /// (`const handler = () => {...}`). None for inline-passed
    /// lambdas (`.map(x => x.id)`).
    assigned_name: Option<Box<str>>,
}

impl Lambda {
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
        enclosing_callable_id: NodeId,
        assigned_name: Option<&str>,
    ) -> Result<Self, LambdaConstructionError> {
        if name.is_empty() {
            return Err(LambdaConstructionError::EmptyName);
        }
        if file_path.is_empty() {
            return Err(LambdaConstructionError::EmptyFilePath);
        }
        let id = NodeId::new(NodeKind::Lambda, repo, file_path, name)
            .map_err(LambdaConstructionError::Id)?;
        Ok(Lambda {
            id,
            name: name.into(),
            signature: signature.into(),
            parameters,
            return_type: return_type.map(Into::into),
            source_range,
            visibility,
            enclosing_callable_id,
            assigned_name: assigned_name.map(Into::into),
        })
    }

    pub fn enclosing_callable_id(&self) -> &NodeId {
        &self.enclosing_callable_id
    }

    pub fn assigned_name(&self) -> Option<&str> {
        self.assigned_name.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LambdaConstructionError {
    EmptyName,
    EmptyFilePath,
    Id(crate::NodeIdConstructionError),
}

impl std::fmt::Display for LambdaConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyName => f.write_str("Lambda: name must not be empty"),
            Self::EmptyFilePath => f.write_str("Lambda: file_path must not be empty"),
            Self::Id(e) => write!(f, "Lambda: ID construction failed: {e}"),
        }
    }
}

impl std::error::Error for LambdaConstructionError {}
