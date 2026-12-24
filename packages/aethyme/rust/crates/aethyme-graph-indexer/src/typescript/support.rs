//! Structural edges and construction errors.

use super::*;

pub(in crate::typescript) fn structural_edge(
    attributes: EdgeAttributes,
    src: NodeId,
    dst: NodeId,
) -> Edge {
    Edge::new(src, dst, attributes, Source::Structure, Confidence::FULL)
}

pub(in crate::typescript) fn node_construction_err(
    e: impl std::fmt::Display,
) -> LanguageIndexError {
    LanguageIndexError::NodeConstruction {
        message: e.to_string(),
    }
}
