//! The worker's status and pending work.

use super::*;

impl Broker {
    pub(in super::super) fn defer_artifact_sweep_worker(
        &mut self,
        reason: &str,
    ) -> Result<(), BrokerOpError> {
        let retry_after = now_ms().saturating_add(ARTIFACT_SWEEP_WORKER_RETRY_MS);
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, &retry_after.to_string())?;
        self.write_artifact_sweep_worker_status(reason)
    }

    pub(in super::super) fn write_artifact_sweep_worker_status(
        &mut self,
        status: &str,
    ) -> Result<(), BrokerOpError> {
        // The value is intentionally bounded and replaced rather than logged
        // to a file that could itself grow without limit.
        let bounded = status.chars().take(160).collect::<String>();
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_WORKER_STATUS_KEY, &bounded)?;
        Ok(())
    }

    /// Whether a recovery request remains durable. The worker advances a
    /// separate completed generation only after a complete cache-only lap;
    /// interruptions retain this marker and the existing sweep cursor/tree.
    pub(crate) fn artifact_sweep_recovery_requested(&mut self) -> Result<bool, BrokerOpError> {
        let requested = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(requested > completed)
    }

    /// An earlier pass stopped at its budget and has not finished a lap since.
    pub(in super::super) fn artifact_sweep_backlog_pending(
        &mut self,
    ) -> Result<bool, BrokerOpError> {
        let cursor = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let partial = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_PROGRESS_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(cursor != 0 || partial != 0 || self.artifact_sweep_recovery_requested()?)
    }
}
