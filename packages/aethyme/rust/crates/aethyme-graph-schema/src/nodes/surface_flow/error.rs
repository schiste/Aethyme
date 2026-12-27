//! The construction error.

use crate::{InvalidSourceRange, NodeIdConstructionError, NodeKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SurfaceFlowNodeConstructionError {
    WrongKind { kind: NodeKind },
    EmptyPath,
    EmptyName,
    Id(NodeIdConstructionError),
    Range(InvalidSourceRange),
}

impl std::fmt::Display for SurfaceFlowNodeConstructionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongKind { kind } => {
                write!(
                    f,
                    "SurfaceFlowNode: {kind:?} is not a Surface/Flow node kind"
                )
            }
            Self::EmptyPath => f.write_str("SurfaceFlowNode: path must not be empty"),
            Self::EmptyName => f.write_str("SurfaceFlowNode: name must not be empty"),
            Self::Id(e) => write!(f, "SurfaceFlowNode id: {e}"),
            Self::Range(e) => write!(f, "SurfaceFlowNode range: {e}"),
        }
    }
}

impl std::error::Error for SurfaceFlowNodeConstructionError {}
