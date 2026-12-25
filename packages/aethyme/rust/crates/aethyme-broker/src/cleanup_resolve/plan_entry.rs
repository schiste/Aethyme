//! The entry points of planning.

use super::*;

impl Broker {
    /// Plan preserving one closed session's worktree before removing it.
    /// Read-only: nothing is written or removed.
    pub fn cleanup_resolve_plan(
        &self,
        session_id: i64,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        self.cleanup_resolve_plan_with_limits(
            session_id,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
        )
    }

    /// Plan compact recovery followed by retirement of one closed session's
    /// checkout, including one ordinary cleanup can already remove. Adopted
    /// rows require the explicit opt-in again when applying this plan.
    pub fn cleanup_resolve_retirement_plan(
        &self,
        session_id: i64,
        allow_adopted: bool,
    ) -> Result<CleanupResolvePlan, BrokerOpError> {
        let context = self.cleanup_resolve_retirement_context()?;
        self.cleanup_resolve_retirement_plan_with_context(session_id, allow_adopted, &context)
    }

    /// Capture shared immutable inputs once for an exact-target batch.
    pub(crate) fn cleanup_resolve_retirement_context(
        &self,
    ) -> Result<CleanupResolveRetirementContext, BrokerOpError> {
        self.cleanup_resolve_retirement_context_until(None)
    }

    pub(crate) fn cleanup_resolve_retirement_context_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<CleanupResolveRetirementContext, BrokerOpError> {
        let _git_deadline = deadline.map(crate::git::limit_git_until);
        let delivery_targets = self.cleanup_delivery_targets()?;
        let live_checkouts = self.cleanup_live_checkout_snapshot(deadline)?;
        Ok(CleanupResolveRetirementContext {
            ancestry_memo: PlanAncestryMemo::for_delivery_targets(&delivery_targets, deadline),
            delivery_targets,
            live_checkouts,
            deadline,
        })
    }
}
