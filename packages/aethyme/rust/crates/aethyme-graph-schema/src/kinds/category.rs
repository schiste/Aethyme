//! The categories of [`NodeKind`](super::NodeKind).

use serde::{Deserialize, Serialize};

use super::UnknownNodeKindCategory;

/// Categories of node kinds, used for tier-decision and query routing.
///
/// Categories are part of the schema's stable surface: they appear in
/// derived facts (`is_callable`, `is_type_definition`) and in query
/// filters. Adding a new category is a contract change; reordering is
/// a contract change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKindCategory {
    Container,
    Callable,
    TypeDefining,
    SubSymbol,
    NonCode,
    PartialKnowledge,
    SurfaceFlowNode,
}

impl NodeKindCategory {
    /// Canonical snake_case name. Mirrors [`NodeKind::name`](super::NodeKind::name) in shape and
    /// rationale: provides a string form that doesn't require pulling
    /// `serde_json` into production code paths just to log a category.
    pub const fn name(self) -> &'static str {
        match self {
            NodeKindCategory::Container => "container",
            NodeKindCategory::Callable => "callable",
            NodeKindCategory::TypeDefining => "type_defining",
            NodeKindCategory::SubSymbol => "sub_symbol",
            NodeKindCategory::NonCode => "non_code",
            NodeKindCategory::PartialKnowledge => "partial_knowledge",
            NodeKindCategory::SurfaceFlowNode => "surface_flow_node",
        }
    }

    /// Inverse of [`NodeKindCategory::name`]. Mirrors
    /// [`NodeKind::from_name`](super::NodeKind::from_name)'s `Result` shape so that consumers see a
    /// uniform error-handling pattern across the two enums.
    pub fn from_name(name: &str) -> Result<NodeKindCategory, UnknownNodeKindCategory> {
        Ok(match name {
            "container" => NodeKindCategory::Container,
            "callable" => NodeKindCategory::Callable,
            "type_defining" => NodeKindCategory::TypeDefining,
            "sub_symbol" => NodeKindCategory::SubSymbol,
            "non_code" => NodeKindCategory::NonCode,
            "partial_knowledge" => NodeKindCategory::PartialKnowledge,
            "surface_flow_node" => NodeKindCategory::SurfaceFlowNode,
            _ => {
                return Err(UnknownNodeKindCategory { given: name.into() });
            }
        })
    }
}

/// Every category in declaration order. Parallel to [`ALL_NODE_KINDS`](super::ALL_NODE_KINDS):
/// gives consumers a canonical iteration handle that does not depend on
/// reflecting the enum. Order is the same as the source enum, which
/// matches the bincode discriminant order — keep in sync.
pub const ALL_NODE_KIND_CATEGORIES: &[NodeKindCategory] = &[
    NodeKindCategory::Container,
    NodeKindCategory::Callable,
    NodeKindCategory::TypeDefining,
    NodeKindCategory::SubSymbol,
    NodeKindCategory::NonCode,
    NodeKindCategory::PartialKnowledge,
    NodeKindCategory::SurfaceFlowNode,
];
