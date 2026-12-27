//! The categories of [`EdgeKind`](super::EdgeKind).

use serde::{Deserialize, Serialize};

use super::UnknownEdgeKindCategory;

/// Categories of edge kinds, parallel to [`crate::kinds::NodeKindCategory`].
///
/// Categories are part of the schema's stable surface. Adding a new
/// category is a contract change; reordering is a contract change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeKindCategory {
    Structural,
    Behavioral,
    Test,
    Documentation,
    SurfaceFlowEdge,
}

impl EdgeKindCategory {
    /// Canonical snake_case name. Parallel to
    /// [`crate::kinds::NodeKindCategory::name`].
    pub const fn name(self) -> &'static str {
        match self {
            EdgeKindCategory::Structural => "structural",
            EdgeKindCategory::Behavioral => "behavioral",
            EdgeKindCategory::Test => "test",
            EdgeKindCategory::Documentation => "documentation",
            EdgeKindCategory::SurfaceFlowEdge => "surface_flow_edge",
        }
    }

    /// Inverse of [`EdgeKindCategory::name`](Self::name). Returns
    /// [`UnknownEdgeKindCategory`] for unknown names.
    pub fn from_name(name: &str) -> Result<EdgeKindCategory, UnknownEdgeKindCategory> {
        Ok(match name {
            "structural" => EdgeKindCategory::Structural,
            "behavioral" => EdgeKindCategory::Behavioral,
            "test" => EdgeKindCategory::Test,
            "documentation" => EdgeKindCategory::Documentation,
            "surface_flow_edge" => EdgeKindCategory::SurfaceFlowEdge,
            _ => {
                return Err(UnknownEdgeKindCategory { given: name.into() });
            }
        })
    }
}

/// Every category in declaration order. Parallel to
/// [`crate::kinds::ALL_NODE_KIND_CATEGORIES`].
pub const ALL_EDGE_KIND_CATEGORIES: &[EdgeKindCategory] = &[
    EdgeKindCategory::Structural,
    EdgeKindCategory::Behavioral,
    EdgeKindCategory::Test,
    EdgeKindCategory::Documentation,
    EdgeKindCategory::SurfaceFlowEdge,
];
