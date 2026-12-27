//! The storage ledger advice the broker shows.

use super::*;

impl crate::Broker {
    /// `broker status` advice from the storage ledger. Also registers this
    /// repository's configured worktree root (an exact path from its own
    /// configuration, never a guess) and its gate cache budget. Cheap: one
    /// small file read and a statvfs per root.
    pub(crate) fn storage_ledger_advice(&self) -> Vec<crate::StatusAdvice> {
        let Some(host_state) = self.storage_context().host_state_dir.clone() else {
            return Vec::new();
        };
        if !host_state.is_dir() || !check::enabled(&host_state) {
            return Vec::new();
        }
        let gate_storage = self.storage_context().gate_storage_locations();
        if let Some(location) = crate::gate_cache_gc::location_in(self.main_root(), &gate_storage)
            && let Ok(policy) = crate::retention::load_retention_policy(self.main_root())
        {
            check::register_gate_budget(
                &host_state,
                &location.repository_key,
                policy.gate_cache_bytes_budget,
            );
        }
        if let Ok(plan) = self.worktree_root_plan()
            && let Some(root) = plan.preferred_root
            && !root.starts_with(self.main_root())
        {
            check::register_root(
                &host_state,
                &root,
                RootKind::WorktreeRoot,
                Some(self.main_root()),
            );
        }
        cli::status_advice(&host_state)
    }
}
