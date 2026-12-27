//! The ways to apply a plan.

use super::*;

impl Broker {
    pub fn gc_apply(&mut self, confirm: &str) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_bounded(confirm, None)
    }

    /// Apply a plan made with `--include-active-gate-cache`. The digest binds
    /// the exact candidate set, so a plain apply of such a digest is refused
    /// as stale rather than silently taking the narrower set.
    pub fn gc_apply_including_active_gate_cache(
        &mut self,
        confirm: &str,
    ) -> Result<GcApplyReport, BrokerOpError> {
        self.gc_apply_with(confirm, None, true, None)
    }

    /// CLI apply uses the same scan mode as the plan command. An existing
    /// journal is still resumed directly; this deadline only covers the fresh
    /// plan needed when no journal exists.
    pub(crate) fn gc_apply_for_cli(
        &mut self,
        confirm: &str,
        include_active_gate_cache: bool,
        full_scan: bool,
        exclude_orphans: bool,
    ) -> Result<GcApplyReport, BrokerOpError> {
        let planning_deadline = (!full_scan).then(|| Instant::now() + MANUAL_GC_PLAN_BUDGET);
        // The explicit apply confirms checkout trash entries nothing else
        // can (their mover's start time was unreadable), when they still
        // match their recorded identity and no open session uses the path.
        self.confirm_stale_pending_trash_rows();
        // The operator's `gc apply` waits for a holder; every other apply
        // (a broker open resuming a confirmed journal) fails fast.
        self.gc_apply_with_scope(
            confirm,
            None,
            include_active_gate_cache,
            planning_deadline,
            exclude_orphans,
            GC_LOCK_FOREGROUND_WAIT,
        )
    }
}
