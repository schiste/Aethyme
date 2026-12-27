//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return bounded symbol/path seeds for usage-boundary flows.
    pub fn usage_boundary_candidates(
        &self,
        scope: &str,
        symbol_kind: Option<StoredNodeKind>,
        limit: usize,
    ) -> Result<Vec<UsageBoundaryCandidate>, GraphStoreError> {
        usage_boundary_candidates_from(&self.db, scope, symbol_kind, limit)
    }

    /// Return bounded ingress candidates for task tokens without scanning all
    /// nodes or all edges.
    pub fn entrypoints_for_task<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError> {
        entrypoints_for_task_from(&self.db, tokens)
    }
}

impl ReadOnlyGraphStore {
    /// Return bounded symbol/path seeds for usage-boundary flows.
    pub fn usage_boundary_candidates(
        &self,
        scope: &str,
        symbol_kind: Option<StoredNodeKind>,
        limit: usize,
    ) -> Result<Vec<UsageBoundaryCandidate>, GraphStoreError> {
        usage_boundary_candidates_from(&self.db, scope, symbol_kind, limit)
    }

    /// Return bounded ingress candidates for task tokens without scanning all
    /// nodes or all edges.
    pub fn entrypoints_for_task<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError> {
        entrypoints_for_task_from(&self.db, tokens)
    }
}
