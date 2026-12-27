//! Building the graph.

use super::*;

impl RepositoryMap {
    pub(super) fn index(&self) -> &MapIndex {
        self.index.get_or_init(|| MapIndex::build(self))
    }

    /// Memoized `GraphSignals` for this map. Computed on first call,
    /// reused across every subsequent call against the same map.
    pub fn signals(&self) -> &crate::graph::signals::GraphSignals {
        self.signals
            .get_or_init(|| crate::graph::signals::evaluate_graph_signals(self))
    }

    pub fn display_for(&self, value: &str) -> String {
        self.index()
            .display_by_id
            .get(value)
            .cloned()
            .unwrap_or_else(|| value.to_string())
    }

    pub fn area_id_for_target(&self, value: &str) -> Option<String> {
        self.index().area_id_by_id.get(value).cloned().flatten()
    }
}
