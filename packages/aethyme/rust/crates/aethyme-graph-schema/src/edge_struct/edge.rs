//! The [`Edge`] record: its fields, construction and endpoints.

use serde::{Deserialize, Serialize};

use super::{EdgeAttributes, EdgeSite};
use crate::attributes::{BindingKind, Confidence, Source};
use crate::identity::NodeId;

mod facts;
mod language_boundary;
mod sites;

/// A typed edge in the graph.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Edge {
    src_id: NodeId,
    dst_id: NodeId,
    confidence: Confidence,
    source: Source,
    language_boundary: bool,
    binding_kind: Option<BindingKind>,
    /// Empty for kinds that don't carry sites (Contains, Inherits,
    /// Implements, Documents, etc.). Populated for behavioral
    /// edges (Calls, Reads, Writes, Uses).
    sites: Vec<EdgeSite>,
    attributes: EdgeAttributes,
}

impl Edge {
    pub fn new(
        src_id: NodeId,
        dst_id: NodeId,
        attributes: EdgeAttributes,
        source: Source,
        confidence: Confidence,
    ) -> Self {
        Edge {
            src_id,
            dst_id,
            confidence,
            source,
            language_boundary: false,
            binding_kind: None,
            sites: Vec::new(),
            attributes,
        }
    }

    /// Builder: rewrite the destination node ID.
    ///
    /// Used by the linker pass (Phase 4.5) to point an edge from an
    /// `UnresolvedSymbol` placeholder at a resolved concrete node.
    /// Mutation goes through a builder rather than a plain setter so
    /// the call site is grep-able — edges generally shouldn't be
    /// mutated after construction; the linker is a controlled
    /// exception.
    pub fn with_dst_id(mut self, dst_id: NodeId) -> Self {
        self.dst_id = dst_id;
        self
    }

    pub fn src_id(&self) -> &NodeId {
        &self.src_id
    }

    pub fn dst_id(&self) -> &NodeId {
        &self.dst_id
    }
}
