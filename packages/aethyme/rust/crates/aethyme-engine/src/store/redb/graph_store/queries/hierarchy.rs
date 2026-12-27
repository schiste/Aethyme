//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return children via outgoing `contains` / `defines` edges.
    pub fn children(
        &self,
        id: &str,
        kind: Option<StoredNodeKind>,
    ) -> Result<Vec<NodeDisplay>, GraphStoreError> {
        children_from(&self.db, id, kind)
    }

    /// Return parents via incoming `contains` / `defines` / `belongs_to` edges.
    pub fn parents(
        &self,
        id: &str,
        kind: Option<StoredNodeKind>,
    ) -> Result<Vec<NodeDisplay>, GraphStoreError> {
        parents_from(&self.db, id, kind)
    }
}

impl ReadOnlyGraphStore {
    /// Return children via outgoing `contains` / `defines` edges.
    pub fn children(
        &self,
        id: &str,
        kind: Option<StoredNodeKind>,
    ) -> Result<Vec<NodeDisplay>, GraphStoreError> {
        children_from(&self.db, id, kind)
    }

    /// Return parents via incoming `contains` / `defines` / `belongs_to` edges.
    pub fn parents(
        &self,
        id: &str,
        kind: Option<StoredNodeKind>,
    ) -> Result<Vec<NodeDisplay>, GraphStoreError> {
        parents_from(&self.db, id, kind)
    }
}
