//! Plans that record or bound their scan.

use super::*;

impl Broker {
    /// [`Broker::gc_plan`], also proposing the most recently used entry of
    /// each gate cache kind. That entry is what the next gate reuses, so its
    /// removal is paid back as a cold build of the same size; it is opt-in
    /// (`--include-active-gate-cache`) for when the disk cannot wait (#295).
    pub fn gc_plan_including_active_gate_cache(&mut self) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned(crate::SizeScan::Measure, true)
    }

    /// The same plan assembled without walking a single tree.
    ///
    /// Everything but sizing survives: row queries, blockers, gate logs, and
    /// build-cache discovery are all cheap. Byte totals come from what the
    /// last full audit recorded, so they are floors, and the plan carries no
    /// digest -- a plan that does not know how big things are must not be able
    /// to authorize removing them.
    pub fn gc_plan_recorded(&mut self) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned(crate::SizeScan::Recorded, false)
    }

    pub(in super::super) fn gc_plan_scanned(
        &mut self,
        scan: crate::SizeScan,
        include_active_gate_cache: bool,
    ) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned_until(scan, include_active_gate_cache, None)
    }

    pub(in super::super) fn gc_plan_scanned_until(
        &mut self,
        scan: crate::SizeScan,
        include_active_gate_cache: bool,
        deadline: Option<std::time::Instant>,
    ) -> Result<GcPlan, BrokerOpError> {
        self.gc_plan_scanned_until_scope(scan, include_active_gate_cache, deadline, false)
    }
}
