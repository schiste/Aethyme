//! Node text, structural edges and construction errors.

use super::*;

pub(in crate::php) fn node_text<'a>(node: Node<'_>, content: &'a str) -> &'a str {
    node.utf8_text(content.as_bytes()).unwrap_or("")
}

pub(in crate::php) fn structural_edge(
    attributes: EdgeAttributes,
    src: NodeId,
    dst: NodeId,
) -> Edge {
    Edge::new(src, dst, attributes, Source::Structure, Confidence::FULL)
}

pub(in crate::php) fn node_construction_err(e: impl std::fmt::Display) -> LanguageIndexError {
    LanguageIndexError::NodeConstruction {
        message: e.to_string(),
    }
}
