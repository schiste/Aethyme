//! Activity batches and the watch status.

use super::*;

impl Broker {
    pub fn pull_request_activity_batches(
        &self,
        watch_id: i64,
        include_acknowledged: bool,
    ) -> Result<Vec<PullRequestActivityBatch>, BrokerOpError> {
        self.pull_request_watch(watch_id)?;
        Ok(self
            .store_ref()
            .pull_request_activity_batches(watch_id, include_acknowledged)?)
    }

    pub fn acknowledge_pull_request_activity_batch(
        &mut self,
        batch_id: i64,
        outcome: PullRequestBatchAckOutcome,
        reason: &str,
        now_ms: i64,
    ) -> Result<PullRequestActivityBatch, BrokerOpError> {
        let reason = reason.trim();
        if reason.is_empty() {
            return Err(PullRequestWatchError::Invalid(
                "batch acknowledgment requires a non-empty classification reason".into(),
            )
            .into());
        }
        let reason_digest = format!("{:x}", Sha256::digest(reason.as_bytes()));
        Ok(self.store().acknowledge_pull_request_activity_batch(
            batch_id,
            outcome,
            &reason_digest,
            now_ms,
        )?)
    }

    pub fn set_pull_request_watch_status(
        &mut self,
        id: i64,
        status: PullRequestWatchStatus,
        now_ms: i64,
    ) -> Result<PullRequestWatch, BrokerOpError> {
        let current = self.pull_request_watch(id)?;
        if matches!(
            current.status,
            PullRequestWatchStatus::Completed | PullRequestWatchStatus::Stopped
        ) {
            return Err(PullRequestWatchError::Invalid(format!(
                "terminal watch {id} cannot be resumed or paused"
            ))
            .into());
        }
        Ok(self
            .store()
            .update_pull_request_watch_status(id, status, now_ms, None)?)
    }
}
