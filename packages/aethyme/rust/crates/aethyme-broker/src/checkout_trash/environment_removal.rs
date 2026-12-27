//! Destroying the environments of a checkout before its move.

use super::*;

/// Until dropped, a move into the trash goes ahead when the environments
/// bound to the checkout cannot be destroyed, and marks its row
/// `environments_pending`; the orphan sweep reaps them once the checkout's
/// path is gone.
pub(crate) struct BestEffortEnvironmentsScope(pub(super) bool);

impl BestEffortEnvironmentsScope {
    pub(crate) fn enter() -> Self {
        Self(ENVIRONMENTS_BEST_EFFORT.with(|cell| cell.replace(true)))
    }
}

impl Drop for BestEffortEnvironmentsScope {
    fn drop(&mut self) {
        ENVIRONMENTS_BEST_EFFORT.with(|cell| cell.set(self.0));
    }
}

pub(super) fn destroy_environments(worktree: &Path) -> Result<(), String> {
    #[cfg(test)]
    if FAIL_ENVIRONMENT_DESTROY.with(std::cell::Cell::get) {
        return Err("simulated environment destruction failure".into());
    }
    crate::environments::lifecycle::destroy_for_worktree(worktree).map(|_| ())
}
