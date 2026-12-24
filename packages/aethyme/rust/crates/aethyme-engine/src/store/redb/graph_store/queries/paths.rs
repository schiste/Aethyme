//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return at most `limit` callable ids for one exact file path.
    pub fn function_ids_for_path(
        &self,
        path: &str,
        limit: usize,
    ) -> Result<BoundedFunctionIds, GraphStoreError> {
        function_ids_for_path_from(&self.db, path, limit)
    }

    /// Resolve an exact repo-relative path to the persisted file node.
    pub fn resolve_file_path(&self, path: &str) -> Result<Option<FileNode>, GraphStoreError> {
        resolve_file_path_from(&self.db, path)
    }
}

impl ReadOnlyGraphStore {
    /// Return at most `limit` callable ids for one exact file path.
    pub fn function_ids_for_path(
        &self,
        path: &str,
        limit: usize,
    ) -> Result<BoundedFunctionIds, GraphStoreError> {
        function_ids_for_path_from(&self.db, path, limit)
    }

    /// Resolve an exact repo-relative path to the persisted file node.
    pub fn resolve_file_path(&self, path: &str) -> Result<Option<FileNode>, GraphStoreError> {
        resolve_file_path_from(&self.db, path)
    }
}
