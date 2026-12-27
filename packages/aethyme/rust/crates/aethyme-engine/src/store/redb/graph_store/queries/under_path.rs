//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return all functions whose file path starts with `prefix`.
    pub fn functions_under_path(&self, prefix: &str) -> Result<Vec<FunctionNode>, GraphStoreError> {
        functions_under_path_from(&self.db, prefix)
    }

    /// Return at most `limit` node ids for one exact file path, across all
    /// indexed node kinds. Truncation never silently discards further seeds.
    pub fn node_ids_for_path(
        &self,
        path: &str,
        limit: usize,
    ) -> Result<BoundedNodeIds, GraphStoreError> {
        node_ids_for_path_from(&self.db, path, limit)
    }
}

impl ReadOnlyGraphStore {
    /// Return all functions whose file path starts with `prefix`.
    pub fn functions_under_path(&self, prefix: &str) -> Result<Vec<FunctionNode>, GraphStoreError> {
        functions_under_path_from(&self.db, prefix)
    }

    /// Return at most `limit` node ids for one exact file path, across all
    /// indexed node kinds. Truncation never silently discards further seeds.
    pub fn node_ids_for_path(
        &self,
        path: &str,
        limit: usize,
    ) -> Result<BoundedNodeIds, GraphStoreError> {
        node_ids_for_path_from(&self.db, path, limit)
    }
}
