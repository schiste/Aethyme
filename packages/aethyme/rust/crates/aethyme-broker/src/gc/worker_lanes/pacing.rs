//! Pacing unattended passes.

use super::*;

impl Broker {
    pub(in super::super) fn pass_pacing_fingerprint(&self) -> Option<pass_pacing::Fingerprint> {
        pass_pacing::read_fingerprint(self.store_ref(), self.remote_tracking_default_tip())
    }

    /// Count why this worker was admitted, from the launcher's trigger list.
    pub(in super::super) fn record_unattended_pass_triggers(&self) {
        let names = std::env::var(pass_pacing::TRIGGER_ENV).unwrap_or_default();
        let mut counted = false;
        for name in names.split(',') {
            if let Some(counter) = pass_pacing::trigger_counter(name) {
                crate::phase_telemetry::add(counter, Duration::ZERO);
                counted = true;
            }
        }
        if !counted {
            crate::phase_telemetry::add("gc_pass_trigger_unknown", Duration::ZERO);
        }
    }

    /// Whether requests the worker could not finish are still held: they
    /// stay durable across a deadline deferral or an overrun. Compaction is
    /// left out: it is due without an outside cause and would pin the pass as
    /// acting forever.
    pub(in super::super) fn explicit_requests_held(&mut self) -> bool {
        let artifact = self.artifact_sweep_backlog_pending().unwrap_or(false)
            && crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root());
        artifact
            || self
                .auto_checkout_cleanup_recovery_requested()
                .unwrap_or(false)
            || self
                .session_retirement_recovery_requested()
                .unwrap_or(false)
    }

    /// Record how this pass ended, for the next admission's pacing (see
    /// [`pass_pacing::pass_acted`]).
    pub(in super::super) fn record_unattended_pass_end(
        &mut self,
        start: Option<pass_pacing::Fingerprint>,
    ) {
        let Some(end) = self.pass_pacing_fingerprint() else {
            return;
        };
        let pacing = unattended_pacing::current_summary(now_ms());
        let held = self.explicit_requests_held();
        let acted = pass_pacing::pass_acted(start.as_ref(), &end, pacing.as_ref(), held);
        pass_pacing::write_last_pass(
            self.store_ref(),
            &pass_pacing::LastPass {
                ended_ms: now_ms(),
                acted,
                fingerprint: end,
            },
        );
    }
}
