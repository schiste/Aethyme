//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// List all areas, optionally filtered by depth (1 = top-level, 2 =
    /// nested under top-level, etc). Depth is computed from `path_prefix`.
    pub fn list_areas(&self, depth: Option<u32>) -> Result<Vec<AreaNode>, GraphStoreError> {
        list_areas_from(&self.db, depth)
    }

    /// Outgoing adjacency rows for `entity_id`. Each row carries the partner
    /// (`other`) so callers don't need a second lookup.
    pub fn edges_from(&self, entity_id: &str) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
        collect_adjacency(&self.db, EDGES_OUT, entity_id)
    }
}

impl ReadOnlyGraphStore {
    /// List all areas, optionally filtered by depth.
    pub fn list_areas(&self, depth: Option<u32>) -> Result<Vec<AreaNode>, GraphStoreError> {
        list_areas_from(&self.db, depth)
    }

    /// Outgoing adjacency rows for `entity_id`.
    pub fn edges_from(&self, entity_id: &str) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
        collect_adjacency(&self.db, EDGES_OUT, entity_id)
    }
}
