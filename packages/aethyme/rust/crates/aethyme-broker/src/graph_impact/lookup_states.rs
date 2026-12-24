//! Degraded and bounded lookups.

use super::*;

impl GraphImpactLookup {
    pub fn provider_error(explanation: impl Into<String>) -> Self {
        Self::degraded(GraphImpactStatus::ProviderError, explanation)
    }

    pub(super) fn degraded(status: GraphImpactStatus, explanation: impl Into<String>) -> Self {
        Self {
            mode: GraphImpactMode::Calls,
            status,
            impacted_paths: Vec::new(),
            test_paths: Vec::new(),
            chains: Vec::new(),
            visited_nodes: 0,
            truncated: false,
            explanation: explanation.into(),
        }
    }

    /// Record the relationship mode requested by the caller. The basic
    /// constructors retain their historical Calls default for custom test
    /// providers and other API users that return a synthetic lookup.
    pub fn with_mode(mut self, mode: GraphImpactMode) -> Self {
        self.mode = mode;
        self
    }

    /// Enforce the broker-side result contract even when a provider returns
    /// duplicates, unsafe paths, or more entries than requested. First-seen
    /// order is provider ranking and is preserved.
    pub(crate) fn bounded(mut self, limit: usize) -> Self {
        if self.status != GraphImpactStatus::Ready {
            self.impacted_paths.clear();
            self.test_paths.clear();
            self.chains.clear();
            self.visited_nodes = 0;
            self.truncated = false;
            return self;
        }

        let original_len = self.impacted_paths.len();
        let mut seen = HashSet::new();
        self.impacted_paths
            .retain(|path| is_safe_repo_relative(path) && seen.insert(path.clone()));
        if self.impacted_paths.len() > limit {
            self.impacted_paths.truncate(limit);
        }
        self.truncated |= original_len > self.impacted_paths.len();

        let retained_impact_paths = self.impacted_paths.iter().cloned().collect::<HashSet<_>>();
        let test_limit = limit.saturating_sub(self.impacted_paths.len());
        let original_test_len = self.test_paths.len();
        let mut seen_tests = HashSet::new();
        self.test_paths
            .retain(|path| is_safe_repo_relative(path) && seen_tests.insert(path.clone()));
        let mut new_paths = 0;
        self.test_paths.retain(|path| {
            if retained_impact_paths.contains(path) {
                return true;
            }
            if new_paths == test_limit {
                return false;
            }
            new_paths += 1;
            true
        });
        self.truncated |= original_test_len > self.test_paths.len();

        let retained_paths = self.impacted_paths.iter().cloned().collect::<HashSet<_>>();
        let original_chain_len = self.chains.len();
        let mut seen_callers = HashSet::new();
        self.chains.retain(|chain| {
            is_safe_repo_relative(&chain.changed_file)
                && retained_paths.contains(&chain.caller_file)
                && seen_callers.insert(chain.caller_file.clone())
        });
        self.truncated |= original_chain_len > self.chains.len();
        self
    }
}
