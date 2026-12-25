//! Applying a plan under a deadline.

use super::*;

impl Broker {
    /// Apply or resume an authorized plan. A budget is used by amortized
    /// maintenance; `None` runs until completion or a concrete artifact
    /// failure. Progress is journaled after every bounded batch/item.
    pub fn gc_apply_bounded(
        &mut self,
        confirm: &str,
        budget_ms: Option<u64>,
    ) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_with(confirm, budget_ms, false, None)
    }

    pub(in super::super) fn gc_apply_with(
        &mut self,
        confirm: &str,
        budget_ms: Option<u64>,
        include_active_gate_cache: bool,
        planning_deadline: Option<Instant>,
    ) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_with_scope(
            confirm,
            budget_ms,
            include_active_gate_cache,
            planning_deadline,
            false,
            Duration::ZERO,
        )
    }
}
