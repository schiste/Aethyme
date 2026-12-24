//! The handoff of a pooled slot.

use super::*;

/// A slot from a pool that a submit's gates may give back while they wait for
/// admission, and take again (any slot of the same pool) before they execute.
///
/// The caller keeps owning the slot through `slot`: after the gates it is the
/// slot that is held then, or `None` when the gates gave it back and did not
/// get one again, and the caller cleans up whatever is there. The pool,
/// placement and commit are the ones the caller verified with, so a
/// re-acquired slot is the same kind of checkout of the same merge commit.
pub(crate) struct PooledSlotHandoff<'a> {
    pub(super) slot: std::cell::RefCell<&'a mut Option<ExactTreeVerificationSlot>>,
    pub(super) main_root: &'a Path,
    pub(super) namespace: &'a str,
    pub(super) size: usize,
    pub(super) root_plan: &'a crate::WorktreeRootPlan,
    pub(super) commit: &'a str,
    pub(super) progress: Option<&'a crate::submit_progress::SubmitProgress>,
    /// Moves a released slot's checkout into the trash in one rename, so the
    /// slot frees at once instead of after Git removes the whole tree inline.
    /// `false` (or no trash) leaves the removal to the slot's own cleanup.
    pub(super) trash: Option<SlotTrash<'a>>,
    /// How long a re-acquire waits for a slot before it gives up, so the gate
    /// can hand its held resources on and queue for them again.
    pub(super) hold_bound: Duration,
    /// How many times a gate may re-queue for its resources before it is
    /// deferred.
    pub(super) requeue_limit: u32,
    pub(super) releases: std::cell::Cell<u64>,
    pub(super) reacquires: std::cell::Cell<u64>,
}

/// Moves a verification slot's checkout into the trash; true when moved.
pub(crate) type SlotTrash<'a> = &'a dyn Fn(&crate::BrokerStore, &Path) -> bool;

impl<'a> PooledSlotHandoff<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        slot: &'a mut Option<ExactTreeVerificationSlot>,
        main_root: &'a Path,
        namespace: &'a str,
        size: usize,
        root_plan: &'a crate::WorktreeRootPlan,
        commit: &'a str,
        progress: Option<&'a crate::submit_progress::SubmitProgress>,
    ) -> Self {
        Self {
            slot: std::cell::RefCell::new(slot),
            main_root,
            namespace,
            size,
            root_plan,
            commit,
            progress,
            trash: None,
            hold_bound: crate::gates::SLOT_WAIT_WHILE_HOLDING_ADMISSION,
            requeue_limit: crate::gates::MAX_SLOT_WAIT_REQUEUES,
            releases: std::cell::Cell::new(0),
            reacquires: std::cell::Cell::new(0),
        }
    }

    /// Hand a released slot's checkout to `trash` instead of removing it
    /// inline.
    pub(crate) fn with_trash(mut self, trash: SlotTrash<'a>) -> Self {
        self.trash = Some(trash);
        self
    }

    /// Wait at most `bound` for a slot on each re-acquire.
    #[cfg(test)]
    pub(crate) fn with_hold_bound(mut self, bound: Duration) -> Self {
        self.hold_bound = bound;
        self
    }

    /// Let a gate re-queue at most `limit` times before it is deferred.
    #[cfg(test)]
    pub(crate) fn with_requeue_limit(mut self, limit: u32) -> Self {
        self.requeue_limit = limit;
        self
    }
}
