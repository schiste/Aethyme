//! The guard held while `finish` removes a proven checkout.

use super::*;

/// Whether `finish` is removing `session_id`'s proven checkout on this
/// thread: the removal moves it into the trash in one rename instead of
/// `git worktree remove` deleting it under the lifecycle claim.
pub(in super::super) fn in_finish_retirement(session_id: i64) -> bool {
    FINISH_RETIREMENT.with(std::cell::Cell::get) == Some(session_id)
}

/// Marks `finish`'s removal of `session_id`'s checkout until dropped.
pub(in super::super) struct FinishRetirementScope(pub(super) Option<i64>);

impl FinishRetirementScope {
    pub(in super::super) fn enter(session_id: i64) -> Self {
        Self(FINISH_RETIREMENT.with(|cell| cell.replace(Some(session_id))))
    }
}

impl Drop for FinishRetirementScope {
    fn drop(&mut self) {
        FINISH_RETIREMENT.with(|cell| cell.set(self.0));
    }
}
