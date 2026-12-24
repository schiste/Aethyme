//! Submit and find jobs.

use super::*;

impl JobStore {
    #[cfg(unix)]
    pub(crate) fn outstanding_count(&self, repository: &str) -> Result<usize, JobError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM service_jobs WHERE repository=?1 AND state IN ('queued','running','interrupted')",
            [repository], |r| r.get(0),
        )?)
    }

    /// Retrying a key always returns its original job, including after a
    /// terminal outcome. New keys join identical outstanding work. A fresh key
    /// after completion creates a fresh plan instead of serving stale results.
    pub fn submit(&mut self, request: &JobRequest, now_ms: i64) -> Result<JobSubmission, JobError> {
        valid_text(&request.repository, "repository")?;
        valid_text(&request.idempotency_key, "idempotency key")?;
        valid_time(now_ms)?;
        let operation = serde_json::to_string(&request.operation)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous: Option<i64> = tx
            .query_row(
                "SELECT job_id FROM service_job_requests WHERE repository=?1 AND request_key=?2",
                params![request.repository, request.idempotency_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = previous {
            let job = read_job(&tx, id)?;
            if job.operation != request.operation || job.deadline_ms != request.deadline_ms {
                return Err(JobError::IdempotencyConflict);
            }
            tx.commit()?;
            return Ok(JobSubmission { job, joined: true });
        }
        if request.deadline_ms <= now_ms {
            return Err(JobError::Invalid("deadline must be in the future".into()));
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM service_jobs WHERE repository=?1 AND operation_json=?2
             AND deadline_ms=?3 AND state IN ('queued','running','interrupted')",
                params![request.repository, operation, request.deadline_ms],
                |r| r.get(0),
            )
            .optional()?;
        let id = if let Some(id) = existing {
            id
        } else {
            tx.execute(
                "INSERT INTO service_jobs(repository,operation_json,deadline_ms,state,created_at_ms,updated_at_ms)
                 VALUES (?1,?2,?3,'queued',?4,?4)",
                params![request.repository, operation, request.deadline_ms, now_ms],
            )?;
            tx.last_insert_rowid()
        };
        tx.execute(
            "INSERT INTO service_job_requests(repository,request_key,job_id) VALUES (?1,?2,?3)",
            params![request.repository, request.idempotency_key, id],
        )?;
        let job = read_job(&tx, id)?;
        tx.commit()?;
        Ok(JobSubmission {
            job,
            joined: existing.is_some(),
        })
    }

    pub fn get(&self, id: i64) -> Result<JobRecord, JobError> {
        read_job(&self.conn, id)
    }

    /// A lost reply can be reconciled without knowing the server's job ID.
    pub fn find_request(&self, repository: &str, key: &str) -> Result<Option<JobRecord>, JobError> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT job_id FROM service_job_requests WHERE repository=?1 AND request_key=?2",
                params![repository, key],
                |r| r.get(0),
            )
            .optional()?;
        id.map(|id| self.get(id)).transpose()
    }
}
