//! The ways to ask for a plan.

use super::*;

impl Broker {
    /// Select the checkouts every proof currently allows removing. Removes
    /// nothing; [`Self::auto_cleanup_apply`] re-checks each before acting.
    pub(crate) fn auto_cleanup_plan(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<AutoCleanupPlan, BrokerOpError> {
        self.auto_cleanup_plan_limited(deadline, AUTO_CLEANUP_MAX_SELECTED_PER_PASS)
    }

    /// [`Self::auto_cleanup_plan`] that stops once `max_selected` checkouts
    /// are selected, leaving the cursor on the last one judged.
    pub(crate) fn auto_cleanup_plan_limited(
        &mut self,
        deadline: Option<Instant>,
        max_selected: usize,
    ) -> Result<AutoCleanupPlan, BrokerOpError> {
        self.auto_cleanup_plan_selecting(deadline, max_selected, RemovalSelection::Probe)
    }

    /// [`Self::auto_cleanup_plan_limited`] running the lanes `selection`
    /// names. Only the order and number of groups judged differ; every
    /// judged group goes through the same proofs, except that a group the
    /// database or the keep memo keeps is kept without them.
    pub(crate) fn auto_cleanup_plan_selecting(
        &mut self,
        deadline: Option<Instant>,
        max_selected: usize,
        selection: RemovalSelection,
    ) -> Result<AutoCleanupPlan, BrokerOpError> {
        let _span = crate::phase_telemetry::span("auto_cleanup_plan");
        self.auto_cleanup_plan_with_group_inspector_limited(
            deadline,
            max_selected,
            selection,
            true,
            |broker, group, live, live_worktrees, deadline| {
                broker.auto_cleanup_candidate_for_group(group, live, live_worktrees, deadline)
            },
        )
    }

    /// Planner seam used to verify that cursor rotation happens before
    /// per-group Git and ownership work. The injected inspection judges every
    /// group: no database or memo keep runs ahead of it.
    #[cfg(test)]
    pub(super) fn auto_cleanup_plan_with_group_inspector<F>(
        &mut self,
        deadline: Option<Instant>,
        inspect_group: F,
    ) -> Result<AutoCleanupPlan, BrokerOpError>
    where
        F: FnMut(
            &mut Self,
            &AutoCleanupCheckoutGroup,
            &[Session],
            &[ResolvedWorktreePath],
            Option<Instant>,
        ) -> Result<AutoCleanupGroupInspection, BrokerOpError>,
    {
        self.auto_cleanup_plan_with_group_inspector_limited(
            deadline,
            AUTO_CLEANUP_MAX_SELECTED_PER_PASS,
            RemovalSelection::Probe,
            false,
            inspect_group,
        )
    }
}
