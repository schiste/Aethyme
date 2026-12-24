//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Read a typed node by canonical id.
    pub fn get_node(&self, id: &str) -> Result<Option<StoredNode>, GraphStoreError> {
        get_node_from(&self.db, id)
    }

    /// Read typed nodes by canonical id, preserving input order and omitting
    /// missing ids.
    pub fn get_nodes<S: AsRef<str>>(&self, ids: &[S]) -> Result<Vec<StoredNode>, GraphStoreError> {
        get_nodes_from(&self.db, ids)
    }
}

impl ReadOnlyGraphStore {
    /// Read a typed node by canonical id.
    pub fn get_node(&self, id: &str) -> Result<Option<StoredNode>, GraphStoreError> {
        get_node_from(&self.db, id)
    }

    /// Read typed nodes by canonical id, preserving input order and omitting
    /// missing ids.
    pub fn get_nodes<S: AsRef<str>>(&self, ids: &[S]) -> Result<Vec<StoredNode>, GraphStoreError> {
        get_nodes_from(&self.db, ids)
    }
}
