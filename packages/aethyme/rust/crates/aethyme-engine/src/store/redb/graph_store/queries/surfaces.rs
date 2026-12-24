//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return bounded repo-relative paths with matching Surface/Flow behavior.
    pub fn surface_paths_for_behavior<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SurfacePathCandidate>, GraphStoreError> {
        surface_paths_for_behavior_from(&self.db, tokens)
    }

    /// Return bounded credential issue/store/use/validation candidates.
    pub fn credential_flow_candidates<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError> {
        credential_flow_candidates_from(&self.db, tokens)
    }
}

impl ReadOnlyGraphStore {
    /// Return bounded repo-relative paths with matching Surface/Flow behavior.
    pub fn surface_paths_for_behavior<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SurfacePathCandidate>, GraphStoreError> {
        surface_paths_for_behavior_from(&self.db, tokens)
    }

    /// Return bounded credential issue/store/use/validation candidates.
    pub fn credential_flow_candidates<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SurfaceFlowCandidate>, GraphStoreError> {
        credential_flow_candidates_from(&self.db, tokens)
    }
}
