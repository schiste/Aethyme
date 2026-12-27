//! The ways to ask for a plan.

use super::*;

impl Broker {
    /// The full audit: walk every retained worktree, build cache and orphaned
    /// root, and size what it finds.
    ///
    /// This is the expensive path, and the only one whose digest authorizes
    /// `gc apply`. On the machine behind #176 it took over five minutes, which
    /// is acceptable for something an operator asks for and unacceptable for
    /// anything that runs on its own -- hence [`Broker::gc_plan_recorded`].
    pub fn gc_plan(&mut self) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned(crate::SizeScan::Measure, false)
    }

    /// The default operator-facing plan is cooperative and deadline-bound.
    /// `full_scan` selects the exhaustive compatibility path explicitly.
    pub(crate) fn gc_plan_for_cli(
        &mut self,
        include_active_gate_cache: bool,
        full_scan: bool,
        exclude_orphans: bool,
    ) -> Result<GcPlan, BrokerOpError> {
        let deadline = (!full_scan).then(|| Instant::now() + MANUAL_GC_PLAN_BUDGET);
        self.gc_plan_scanned_until_scope(
            crate::SizeScan::Measure,
            include_active_gate_cache,
            deadline,
            exclude_orphans,
        )
    }

    pub(crate) fn gc_plan_for_service(
        &mut self,
        include_active_gate_cache: bool,
        full_scan: bool,
        deadline: Instant,
    ) -> Result<GcPlan, BrokerOpError> {
        let deadline = if full_scan {
            deadline
        } else {
            deadline.min(Instant::now() + MANUAL_GC_PLAN_BUDGET)
        };
        self.gc_plan_scanned_until(
            crate::SizeScan::Measure,
            include_active_gate_cache,
            Some(deadline),
        )
    }
}
