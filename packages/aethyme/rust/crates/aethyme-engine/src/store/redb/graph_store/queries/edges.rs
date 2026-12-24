//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Incoming adjacency rows for `entity_id`. The `O(in_degree)` shape
    /// from the dead-code algorithm fix — the whole reason EDGES_IN exists
    /// from day one in this schema.
    pub fn edges_to(&self, entity_id: &str) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
        collect_adjacency(&self.db, EDGES_IN, entity_id)
    }
}

impl ReadOnlyGraphStore {
    /// Incoming adjacency rows for `entity_id`.
    pub fn edges_to(&self, entity_id: &str) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
        collect_adjacency(&self.db, EDGES_IN, entity_id)
    }

    pub(crate) fn edge_count(&self) -> Result<u64, GraphStoreError> {
        edge_count_from(&self.db)
    }

    /// Return all persisted logical edges from the outgoing adjacency table.
    pub fn all_edges(&self) -> Result<Vec<Edge>, GraphStoreError> {
        all_edges_from(&self.db)
    }
}
