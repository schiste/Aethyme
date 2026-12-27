//! Entry points that acquire a slot.

use super::*;

impl ExactTreeVerificationSlot {
    /// Where the slot's checkout lives.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub(crate) fn acquire(main_root: &Path, namespace: &str) -> Result<Self, BrokerOpError> {
        let root_plan = default_worktree_root_plan(main_root);
        Self::acquire_with_worktree_root_plan(main_root, namespace, &root_plan)
    }

    pub(crate) fn acquire_with_worktree_root_plan(
        main_root: &Path,
        namespace: &str,
        root_plan: &crate::WorktreeRootPlan,
    ) -> Result<Self, BrokerOpError> {
        Self::acquire_at(
            main_root,
            plan_slot_placement_with_worktree_root_plan(main_root, namespace, root_plan),
        )
    }
}
