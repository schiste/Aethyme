//! Building the graph.

use super::*;

impl RepositoryMap {
    /// Indices into `self.edges` of every edge whose `to` matches `target_id`.
    /// Returns an empty slice when the target has no incoming edges.
    ///
    /// Replaces the O(|edges|) full scan that `function_usage_fact` and
    /// other "who points at this node" callers used to do.
    pub fn edges_to(&self, target_id: &str) -> &[usize] {
        self.index()
            .edges_in_by_target_id
            .get(target_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
