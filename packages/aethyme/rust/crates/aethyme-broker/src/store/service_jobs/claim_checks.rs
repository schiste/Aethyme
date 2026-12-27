//! Interrupted workers and claim validation.

use super::*;

impl JobStore {
    /// Call only after independently fencing this exact worker generation.
    /// This is not a timeout or liveness detector: an elapsed deadline alone
    /// cannot prove a worker is gone. Interrupted jobs continue to deduplicate
    /// requests and cannot be claimed again or completed by the stale claim.
    pub fn interrupt_worker(&mut self, worker: &str, now_ms: i64) -> Result<usize, JobError> {
        valid_text(worker, "worker")?;
        valid_time(now_ms)?;
        Ok(self.conn.execute(
            "UPDATE service_jobs SET state='interrupted',worker=NULL,claim_token=NULL,
             updated_at_ms=MAX(updated_at_ms,?1) WHERE state='running' AND worker=?2",
            params![now_ms, worker],
        )?)
    }
}

pub(super) fn require_claim(conn: &Connection, claim: &JobClaim) -> Result<JobRecord, JobError> {
    let owned: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM service_jobs WHERE id=?1 AND state='running' AND worker=?2 AND claim_token=?3)",
        params![claim.job.id, claim.worker, claim.token], |r| r.get(0),
    )?;
    if !owned {
        return Err(JobError::ClaimLost(claim.job.id));
    }
    read_job(conn, claim.job.id)
}

pub(super) fn valid_time(now_ms: i64) -> Result<(), JobError> {
    if now_ms < 0 {
        return Err(JobError::Invalid("time must be nonnegative".into()));
    }
    Ok(())
}

pub(super) fn valid_text(text: &str, field: &str) -> Result<(), JobError> {
    if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
        return Err(JobError::Invalid(format!(
            "{field} must contain 1..={MAX_TEXT_BYTES} non-NUL bytes"
        )));
    }
    Ok(())
}
