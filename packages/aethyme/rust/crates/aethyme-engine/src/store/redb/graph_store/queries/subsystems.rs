//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Return bounded subsystem slices matching task tokens.
    pub fn subsystems_matching<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SubsystemCandidate>, GraphStoreError> {
        subsystems_matching_from(&self.db, tokens)
    }

    /// Return behavior-test surfaces directly linked to a surface, symbol, or
    /// owning file.
    pub fn tests_for_surface_or_symbol(
        &self,
        id: &str,
    ) -> Result<Vec<NodeDisplay>, GraphStoreError> {
        tests_for_surface_or_symbol_from(&self.db, id)
    }
}

impl ReadOnlyGraphStore {
    /// Return bounded subsystem slices matching task tokens.
    pub fn subsystems_matching<S: AsRef<str>>(
        &self,
        tokens: &[S],
    ) -> Result<Vec<SubsystemCandidate>, GraphStoreError> {
        subsystems_matching_from(&self.db, tokens)
    }

    /// Return behavior-test surfaces directly linked to a surface, symbol, or
    /// owning file.
    pub fn tests_for_surface_or_symbol(
        &self,
        id: &str,
    ) -> Result<Vec<NodeDisplay>, GraphStoreError> {
        tests_for_surface_or_symbol_from(&self.db, id)
    }
}
