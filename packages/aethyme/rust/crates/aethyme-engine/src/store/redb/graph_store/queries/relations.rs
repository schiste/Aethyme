//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return a display-ready relation view for rendered graph flows.
    pub fn relation_view(
        &self,
        id: &str,
        relation: GraphRelation,
    ) -> Result<RedbRelationView, GraphStoreError> {
        relation_view_from(&self.db, id, relation)
    }

    /// Return docs attached to a node through `documents` edges.
    pub fn docs_for(&self, id: &str) -> Result<Vec<DocNode>, GraphStoreError> {
        docs_for_from(&self.db, id)
    }
}

impl ReadOnlyGraphStore {
    /// Return a display-ready relation view for rendered graph flows.
    pub fn relation_view(
        &self,
        id: &str,
        relation: GraphRelation,
    ) -> Result<RedbRelationView, GraphStoreError> {
        relation_view_from(&self.db, id, relation)
    }

    /// Return docs attached to a node through `documents` edges.
    pub fn docs_for(&self, id: &str) -> Result<Vec<DocNode>, GraphStoreError> {
        docs_for_from(&self.db, id)
    }
}
