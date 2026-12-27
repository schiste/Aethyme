//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Read a display-ready projection for one typed node.
    pub fn node_display(&self, id: &str) -> Result<Option<NodeDisplay>, GraphStoreError> {
        node_display_from(&self.db, id)
    }

    /// Return the area id associated with a node id or exact file path.
    pub fn area_for_node(&self, id_or_path: &str) -> Result<Option<String>, GraphStoreError> {
        area_for_node_from(&self.db, id_or_path)
    }
}

impl ReadOnlyGraphStore {
    /// Read a display-ready projection for one typed node.
    pub fn node_display(&self, id: &str) -> Result<Option<NodeDisplay>, GraphStoreError> {
        node_display_from(&self.db, id)
    }

    /// Return the area id associated with a node id or exact file path.
    pub fn area_for_node(&self, id_or_path: &str) -> Result<Option<String>, GraphStoreError> {
        area_for_node_from(&self.db, id_or_path)
    }
}
