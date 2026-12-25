//! Remembering checkouts whose status timed out.

use super::*;

pub(super) fn timed_out_before(worktree: &Path) -> bool {
    TIMED_OUT
        .lock()
        .ok()
        .is_some_and(|set| set.as_ref().is_some_and(|set| set.contains(worktree)))
}

pub(crate) fn remember_timeout(worktree: &Path) {
    if let Ok(mut set) = TIMED_OUT.lock() {
        set.get_or_insert_with(Default::default)
            .insert(worktree.to_path_buf());
    }
}

/// The status budget of the idle strip's look with `remaining` of the
/// checkout's time left: [`IDLE_STRIP_STATUS_BUDGET_MAX`] while the walk's
/// reserve still fits after it, otherwise what is left of `remaining` beyond
/// that reserve, and never less than the shared [`STATUS_ACTIVITY_BUDGET`]
/// (or `remaining` itself, when that is shorter).
pub(crate) fn idle_strip_status_budget(remaining: Duration) -> Duration {
    IDLE_STRIP_STATUS_BUDGET_MAX
        .min(remaining.saturating_sub(IDLE_STRIP_WALK_RESERVE))
        .max(STATUS_ACTIVITY_BUDGET.min(remaining))
}
