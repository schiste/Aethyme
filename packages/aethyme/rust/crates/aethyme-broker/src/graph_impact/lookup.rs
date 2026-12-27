//! Making a lookup result.

use super::*;

impl GraphImpactLookup {
    pub fn ready(
        impacted_paths: Vec<String>,
        truncated: bool,
        explanation: impl Into<String>,
    ) -> Self {
        Self {
            mode: GraphImpactMode::Calls,
            status: GraphImpactStatus::Ready,
            impacted_paths,
            test_paths: Vec::new(),
            chains: Vec::new(),
            visited_nodes: 0,
            truncated,
            explanation: explanation.into(),
        }
    }

    pub fn ready_with_chains(
        chains: Vec<GraphImpactChain>,
        visited_nodes: usize,
        truncated: bool,
        explanation: impl Into<String>,
    ) -> Self {
        let impacted_paths = chains
            .iter()
            .map(|chain| chain.caller_file.clone())
            .collect();
        Self {
            mode: GraphImpactMode::Calls,
            status: GraphImpactStatus::Ready,
            impacted_paths,
            test_paths: Vec::new(),
            chains,
            visited_nodes,
            truncated,
            explanation: explanation.into(),
        }
    }

    pub fn graph_missing(explanation: impl Into<String>) -> Self {
        Self::degraded(GraphImpactStatus::GraphMissing, explanation)
    }

    pub fn graph_stale(explanation: impl Into<String>) -> Self {
        Self::degraded(GraphImpactStatus::GraphStale, explanation)
    }
}
