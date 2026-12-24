//! A separate, explicitly opened service job database. Legacy broker opens do
//! not create or migrate it. SQL remains in the store layer.

use crate::service::jobs::{
    JobClaim, JobCompletion, JobError, JobOperation, JobProgress, JobRecord, JobRequest, JobState,
    JobSubmission,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::path::Path;
use std::time::Duration;

mod claim_checks;
mod claims;
mod job_rows;
mod opening;
mod submission;

use claim_checks::require_claim;
use claim_checks::valid_text;
use claim_checks::valid_time;
use job_rows::read_job;
use job_rows::valid_message;

const APPLICATION_ID: i64 = 0x41534a31;

const SCHEMA_VERSION: i64 = 1;

const MAX_TEXT_BYTES: usize = 4096;

const MAX_RESULT_BYTES: usize = 1024 * 1024;

const SCHEMA: &str = "
CREATE TABLE service_jobs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    repository TEXT NOT NULL,
    operation_json TEXT NOT NULL,
    deadline_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN (
        'queued', 'running', 'interrupted', 'succeeded', 'failed', 'cancelled', 'expired'
    )),
    worker TEXT,
    claim_token TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    cancellation_requested INTEGER NOT NULL DEFAULT 0 CHECK(cancellation_requested IN (0,1)),
    progress_json TEXT,
    completion_json TEXT,
    CHECK((state = 'running' AND worker IS NOT NULL AND claim_token IS NOT NULL)
       OR (state <> 'running' AND worker IS NULL AND claim_token IS NULL))
);
CREATE UNIQUE INDEX service_jobs_outstanding
    ON service_jobs(repository, operation_json, deadline_ms)
    WHERE state IN ('queued', 'running', 'interrupted');
CREATE TABLE service_job_requests (
    repository TEXT NOT NULL,
    request_key TEXT NOT NULL,
    job_id INTEGER NOT NULL REFERENCES service_jobs(id),
    PRIMARY KEY(repository, request_key)
);
";

/// One connection per caller. SQLite immediate transactions serialize claims,
/// deduplication and state transitions across processes. The caller must select
/// a trusted private database path and fence worker ownership; opening storage
/// is neither service singleton ownership nor repository authorization.
pub struct JobStore {
    conn: Connection,
}

impl JobStore {
    #[cfg(all(test, unix))]
    pub(crate) fn begin_read_snapshot_for_test(&self) -> Result<(), JobError> {
        self.conn
            .execute_batch("BEGIN; SELECT id FROM service_jobs;")?;
        Ok(())
    }
}
