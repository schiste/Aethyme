//! Incoming edges and edge totals.

use super::*;

impl GraphStore {
    /// Same as `symbols_matching`, with caller-provided bounds and filters.
    pub fn symbols_matching_with(
        &self,
        query: &str,
        options: SymbolMatchOptions,
    ) -> Result<Vec<SymbolCandidate>, GraphStoreError> {
        symbols_matching_from(&self.db, query, options)
    }

    /// Return bounded typed anchor candidates for tokenized task text.
    pub fn task_anchor_candidates<S: AsRef<str>>(
        &self,
        task_tokens: &[S],
        limit: usize,
    ) -> Result<Vec<TaskAnchorCandidate>, GraphStoreError> {
        task_anchor_candidates_from(&self.db, task_tokens, limit)
    }
}

impl ReadOnlyGraphStore {
    /// Same as `symbols_matching`, with caller-provided bounds and filters.
    pub fn symbols_matching_with(
        &self,
        query: &str,
        options: SymbolMatchOptions,
    ) -> Result<Vec<SymbolCandidate>, GraphStoreError> {
        symbols_matching_from(&self.db, query, options)
    }

    /// Return bounded typed anchor candidates for tokenized task text.
    pub fn task_anchor_candidates<S: AsRef<str>>(
        &self,
        task_tokens: &[S],
        limit: usize,
    ) -> Result<Vec<TaskAnchorCandidate>, GraphStoreError> {
        task_anchor_candidates_from(&self.db, task_tokens, limit)
    }
}
