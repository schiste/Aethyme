//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return a bounded coverage projection for a generic task class.
    pub fn coverage_for_task_class(
        &self,
        task_class: &str,
    ) -> Result<TaskClassCoverage, GraphStoreError> {
        coverage_for_task_class_from(&self.db, task_class)
    }

    /// Return all typed nodes whose indexed path starts with `prefix`.
    pub fn nodes_under_path(&self, prefix: &str) -> Result<Vec<StoredNode>, GraphStoreError> {
        nodes_under_path_from(&self.db, prefix)
    }
}

impl ReadOnlyGraphStore {
    /// Return a bounded coverage projection for a generic task class.
    pub fn coverage_for_task_class(
        &self,
        task_class: &str,
    ) -> Result<TaskClassCoverage, GraphStoreError> {
        coverage_for_task_class_from(&self.db, task_class)
    }

    /// Return all typed nodes whose indexed path starts with `prefix`.
    pub fn nodes_under_path(&self, prefix: &str) -> Result<Vec<StoredNode>, GraphStoreError> {
        nodes_under_path_from(&self.db, prefix)
    }
}
