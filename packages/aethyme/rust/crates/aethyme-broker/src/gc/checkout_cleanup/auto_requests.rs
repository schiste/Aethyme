//! The automatic cleanup request.

use super::*;

impl Broker {
    /// Record a separate continuation request only when a general automatic
    /// checkout-cleanup pass deferred work. This is called under the sweep's
    /// GC lock; cache backlog alone and FinishDrain never create cleanup
    /// authority.
    pub(in super::super) fn persist_auto_checkout_cleanup_request(
        &mut self,
        scope: ArtifactSweepScope,
        report: &crate::auto_cleanup::AutoCleanupReport,
    ) -> Result<(), BrokerOpError> {
        if !matches!(
            scope,
            ArtifactSweepScope::Inline | ArtifactSweepScope::Drain
        ) {
            return Ok(());
        }
        let retirement_deferred = !report.retirement_deferred_reasons.is_empty();
        self.persist_session_retirement_request(report)?;
        let checkout_deferred = report.deferred > report.retirement_deferred_reasons.len();
        if (!report.enabled && !retirement_deferred) || !checkout_deferred {
            return Ok(());
        }
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        // Keep an existing incomplete generation idempotent. The worker
        // completes it while holding the same lock as this ordinary pass, so
        // a later deferral necessarily creates a fresh generation.
        if requested > completed {
            return Ok(());
        }
        let generation = now_ms()
            .max(requested.saturating_add(1))
            .max(completed.saturating_add(1))
            .max(1);
        self.artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY, &generation.to_string())?;
        self.artifact_sweep_meta_set(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY, "")?;
        Ok(())
    }

    /// Whether a durable whole-checkout cleanup request remains incomplete.
    pub(in super::super) fn auto_checkout_cleanup_recovery_requested(
        &mut self,
    ) -> Result<bool, BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let automatic_removal_enabled =
            crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove);
        Ok(requested > completed
            || (automatic_removal_enabled
                && self.store().next_pending_checkout_cleanup_at()?.is_some()))
    }

    pub(in super::super) fn auto_checkout_cleanup_retry_pending(
        &mut self,
        now: i64,
    ) -> Result<bool, BrokerOpError> {
        let metadata_retry = self
            .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_RETRY_AFTER_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|retry_after| retry_after > now);
        let outbox_retry = self
            .store()
            .next_pending_checkout_cleanup_at()?
            .is_some_and(|retry_after| retry_after > now);
        Ok(metadata_retry || outbox_retry)
    }
}
