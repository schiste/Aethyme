//! Read access to what a fragment holds.

use aethyme_graph_schema::{Edge, Node};

use super::Fragment;

impl Fragment {
    /// All nodes in this fragment, in canonical order (by id).
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// All edges in this fragment, in canonical order (by src,
    /// then dst, then kind).
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    /// Number of nodes.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Number of edges.
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }
}
