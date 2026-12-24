//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return configs attached through explicit incoming value references,
    /// `configures` or
    /// `entrypoint_for` edges.
    pub fn configs_for(&self, id: &str) -> Result<Vec<ConfigNode>, GraphStoreError> {
        configs_for_from(&self.db, id)
    }

    /// Return risk flags attached to a node id, exact path, or path prefix.
    pub fn risk_for_node_or_path(
        &self,
        id_or_path: &str,
    ) -> Result<Vec<RiskFlag>, GraphStoreError> {
        risks_for_node_or_path_from(&self.db, id_or_path)
    }
}

impl ReadOnlyGraphStore {
    /// Return configs attached through explicit incoming value references,
    /// `configures` or
    /// `entrypoint_for` edges.
    pub fn configs_for(&self, id: &str) -> Result<Vec<ConfigNode>, GraphStoreError> {
        configs_for_from(&self.db, id)
    }

    /// Return risk flags attached to a node id, exact path, or path prefix.
    pub fn risk_for_node_or_path(
        &self,
        id_or_path: &str,
    ) -> Result<Vec<RiskFlag>, GraphStoreError> {
        risks_for_node_or_path_from(&self.db, id_or_path)
    }
}
