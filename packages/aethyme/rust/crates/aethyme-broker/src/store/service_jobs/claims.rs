//! Claim, cancel, progress and complete jobs.

use super::*;

impl JobStore {
    /// Claims at most one unexpired queued job. This never retries a running
    /// or interrupted job. `worker` identifies this fenced service generation.
    pub fn claim_next(&mut self, worker: &str, now_ms: i64) -> Result<Option<JobClaim>, JobError> {
        valid_text(worker, "worker")?;
        valid_time(now_ms)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE service_jobs SET state='expired',updated_at_ms=MAX(updated_at_ms,?1)
             WHERE state='queued' AND deadline_ms<=?1",
            [now_ms],
        )?;
        let id: Option<i64> = tx
            .query_row(
                "SELECT id FROM service_jobs WHERE state='queued' ORDER BY id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let claim = if let Some(id) = id {
            tx.execute(
                "UPDATE service_jobs SET state='running',worker=?1,claim_token=lower(hex(randomblob(16))),
                 updated_at_ms=MAX(updated_at_ms,?2) WHERE id=?3",
                params![worker, now_ms, id],
            )?;
            let token = tx.query_row(
                "SELECT claim_token FROM service_jobs WHERE id=?1",
                [id],
                |r| r.get(0),
            )?;
            Some(JobClaim {
                job: read_job(&tx, id)?,
                worker: worker.into(),
                token,
            })
        } else {
            None
        };
        tx.commit()?;
        Ok(claim)
    }

    /// Cancels queued work immediately. Running work only records a request;
    /// callers must not interpret it as proof that side effects have stopped.
    /// Cancellation applies to the shared job and therefore to every joiner.
    pub fn request_cancel(&mut self, id: i64, now_ms: i64) -> Result<JobRecord, JobError> {
        valid_time(now_ms)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        read_job(&tx, id)?;
        tx.execute(
            "UPDATE service_jobs SET cancellation_requested=1,
             state=CASE WHEN state='queued' THEN 'cancelled' ELSE state END,
             updated_at_ms=MAX(updated_at_ms,?1)
             WHERE id=?2 AND state IN ('queued','running','interrupted')",
            params![now_ms, id],
        )?;
        let job = read_job(&tx, id)?;
        tx.commit()?;
        Ok(job)
    }

    pub fn progress(
        &mut self,
        claim: &JobClaim,
        progress: &JobProgress,
        now_ms: i64,
    ) -> Result<JobRecord, JobError> {
        valid_time(now_ms)?;
        valid_message(&progress.message)?;
        if progress
            .total
            .is_some_and(|total| progress.completed > total)
        {
            return Err(JobError::Invalid("progress exceeds total".into()));
        }
        let encoded = serde_json::to_string(progress)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let job = require_claim(&tx, claim)?;
        if job
            .progress
            .is_some_and(|old| progress.completed < old.completed)
        {
            return Err(JobError::Invalid("progress cannot move backwards".into()));
        }
        tx.execute(
            "UPDATE service_jobs SET progress_json=?1,updated_at_ms=MAX(updated_at_ms,?2) WHERE id=?3",
            params![encoded, now_ms, claim.job.id],
        )?;
        let job = read_job(&tx, claim.job.id)?;
        tx.commit()?;
        Ok(job)
    }

    pub fn complete(
        &mut self,
        claim: &JobClaim,
        completion: &JobCompletion,
        now_ms: i64,
    ) -> Result<JobRecord, JobError> {
        valid_time(now_ms)?;
        if let JobCompletion::Failed { message } = completion {
            valid_message(message)?;
        }
        let encoded = serde_json::to_string(completion)?;
        if encoded.len() > MAX_RESULT_BYTES {
            return Err(JobError::Invalid("result exceeds one MiB".into()));
        }
        let state = match completion {
            JobCompletion::Succeeded { .. } => JobState::Succeeded,
            JobCompletion::Failed { .. } => JobState::Failed,
            JobCompletion::Cancelled => JobState::Cancelled,
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_claim(&tx, claim)?;
        tx.execute(
            "UPDATE service_jobs SET state=?1,worker=NULL,claim_token=NULL,completion_json=?2,
             updated_at_ms=MAX(updated_at_ms,?3) WHERE id=?4",
            params![state.as_str(), encoded, now_ms, claim.job.id],
        )?;
        let job = read_job(&tx, claim.job.id)?;
        tx.commit()?;
        Ok(job)
    }
}
