//! The cleanup plan from recorded facts.

use super::*;

impl Broker {
    /// Read-only inventory of retained broker-owned worktrees belonging to
    /// sessions that are already closed in broker state.
    ///
    /// Walks and sizes every retained worktree. This is the expensive path and
    /// the only one whose digest may authorize a removal.
    pub fn cleanup_plan(&self) -> Result<CleanupPlan, BrokerOpError> {
        self.cleanup_plan_scanned(crate::SizeScan::Measure)
    }

    /// The same inventory, assembled from sizes an earlier walk recorded.
    ///
    /// This is what `broker status` and `doctor` use. It touches no worktree
    /// contents, so its byte totals omit anything never measured -- read
    /// `unmeasured_worktree_count` before reporting them as totals -- and it
    /// carries no digest, because a plan that does not know how big things are
    /// must not be able to authorize removing them.
    ///
    /// Before returning it spends `routine_size_budget_ms` measuring at most
    /// one directory, so the records fill in over successive routine checks
    /// instead of waiting for somebody to run `gc plan` (#176).
    pub fn cleanup_plan_recorded(&self) -> Result<CleanupPlan, BrokerOpError> {
        self.cleanup_plan_recorded_within(HEALTH_CHECK_ELIGIBILITY_BUDGET)
    }

    /// [`Self::cleanup_plan_recorded`] with an explicit eligibility budget.
    /// Once `budget` is spent the remaining worktrees are listed with
    /// eligibility not inspected; the plan carries no digest either way, so a
    /// shorter budget can never authorize a removal.
    pub fn cleanup_plan_recorded_within(
        &self,
        budget: std::time::Duration,
    ) -> Result<CleanupPlan, BrokerOpError> {
        let plan = self.cleanup_plan_scanned_within(crate::SizeScan::Recorded, Some(budget))?;
        self.warm_one_size_record(&plan)?;
        Ok(plan)
    }

    pub(super) fn cleanup_plan_recorded_until(
        &self,
        deadline: std::time::Instant,
    ) -> Result<CleanupPlan, BrokerOpError> {
        let budget = deadline.saturating_duration_since(std::time::Instant::now());
        let plan = self.cleanup_plan_scanned_within(crate::SizeScan::Recorded, Some(budget))?;
        if std::time::Instant::now() < deadline {
            self.warm_one_size_record(&plan)?;
        }
        Ok(plan)
    }
}
