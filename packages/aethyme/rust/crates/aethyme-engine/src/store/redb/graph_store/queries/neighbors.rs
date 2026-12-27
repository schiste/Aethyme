//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return incoming or outgoing adjacency, optionally filtered by edge kind.
    pub fn neighbors(
        &self,
        id: &str,
        direction: NeighborDirection,
        kind: Option<EdgeKind>,
    ) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
        neighbors_from(&self.db, id, direction, kind)
    }

    /// Read adjacency while scanning at most `max_raw_rows` stored rows.
    /// The cap applies before `kind` filtering so high-degree mixed-kind
    /// nodes cannot evade the caller's work budget.
    pub fn neighbors_limited(
        &self,
        id: &str,
        direction: NeighborDirection,
        kind: Option<EdgeKind>,
        max_raw_rows: usize,
    ) -> Result<BoundedAdjacency, GraphStoreError> {
        neighbors_limited_from(&self.db, id, direction, kind, max_raw_rows)
    }
}

impl ReadOnlyGraphStore {
    /// Return incoming or outgoing adjacency, optionally filtered by edge kind.
    pub fn neighbors(
        &self,
        id: &str,
        direction: NeighborDirection,
        kind: Option<EdgeKind>,
    ) -> Result<Vec<AdjacencyRecord>, GraphStoreError> {
        neighbors_from(&self.db, id, direction, kind)
    }

    /// Read adjacency while scanning at most `max_raw_rows` stored rows.
    /// See `GraphStore::neighbors_limited` for the conservative truncation
    /// rule at an exactly exhausted budget.
    pub fn neighbors_limited(
        &self,
        id: &str,
        direction: NeighborDirection,
        kind: Option<EdgeKind>,
        max_raw_rows: usize,
    ) -> Result<BoundedAdjacency, GraphStoreError> {
        neighbors_limited_from(&self.db, id, direction, kind, max_raw_rows)
    }
}
