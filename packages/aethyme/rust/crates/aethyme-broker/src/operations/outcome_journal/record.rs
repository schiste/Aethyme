//! Recording a coordinated outcome.

use super::*;

impl Broker {
    /// Record a coordinated operation's outcome once its child has exited.
    ///
    /// See the module invariants: journal first; then `release` (which ends
    /// the operation's host lane and drops its coordination locks, so other
    /// sessions do not queue behind the database), then a bounded, retried
    /// `IMMEDIATE` update bound to this run. Without a journal, `release`
    /// runs only after the record, as before. A database that stays busy
    /// past the budget yields a [`PendingOutcomeRecord`] instead of an error,
    /// as long as the journal was written; without a journal the database
    /// error is returned, which leaves the row for the conservative
    /// unknown-outcome path.
    pub(crate) fn record_coordinated_outcome<R>(
        &mut self,
        operation: &CoordinatedOperation,
        run_nonce: &str,
        status: OperationStatus,
        exit_code: Option<i64>,
        details_json: &str,
        release: R,
    ) -> Result<RecordedOutcome, BrokerOpError>
    where
        R: FnOnce() -> Result<(), BrokerOpError>,
    {
        let started = Instant::now();
        let budget = record_retry_budget();
        let child_finished_at = now_ms();
        let binding = OperationRunBinding {
            operation_id: operation.id,
            session_id: operation.session_id,
            command_json: operation.command_json.clone(),
            created_at: operation.created_at,
            run_nonce: run_nonce.to_string(),
            pid: operation.pid,
        };
        let journal_path = outcome_journal_dir(self.store().db_path())
            .map(|dir| dir.join(journal_file_name(operation.id)));
        let journal = OutcomeJournal {
            schema: OUTCOME_JOURNAL_SCHEMA.into(),
            operation_id: operation.id,
            session_id: operation.session_id,
            command_sha256: command_sha256(&operation.command_json),
            operation_created_at: operation.created_at,
            run_nonce: run_nonce.to_string(),
            writer_pid: operation.pid,
            status: status.as_str().into(),
            exit_code,
            details_json: details_json.into(),
            child_finished_at,
        };
        let journaled = match journal_path.as_deref() {
            Some(path) => match write_journal(path, &journal) {
                Ok(()) => {
                    crate::phase_telemetry::add(
                        "operation_outcome_journal_written",
                        Duration::ZERO,
                    );
                    true
                }
                Err(error) => {
                    crate::phase_telemetry::add(
                        "operation_outcome_journal_write_failed",
                        Duration::ZERO,
                    );
                    eprintln!(
                        "warning: aethyme could not journal operation {}'s outcome before recording it: {error}",
                        operation.id
                    );
                    false
                }
            },
            None => false,
        };
        let mut release = Some(release);
        let mut run_release = || -> Result<(), BrokerOpError> {
            match release.take() {
                Some(release) => release(),
                None => Ok(()),
            }
        };
        if journaled {
            // The outcome is on disk: holding the locks through up to a
            // minute of database retries would only make every other session
            // queue behind a write that is already decided. A writer that
            // takes the lock now replays this journal before its write-block
            // check.
            run_release()?;
            crate::phase_telemetry::add("operation_outcome_locks_released_early", Duration::ZERO);
        }
        let observed = |pending: Option<PendingOutcomeRecord>,
                        conflict: Option<OutcomeConflict>| {
            let mut observed = operation.clone();
            observed.status = status;
            observed.exit_code = exit_code;
            observed.details_json = Some(details_json.to_string());
            observed.updated_at = child_finished_at;
            observed.finished_at = Some(child_finished_at);
            RecordedOutcome {
                operation: observed,
                pending,
                conflict,
            }
        };
        let mut attempts: u32 = 0;
        let mut backoff = FIRST_BACKOFF;
        let finish = |outcome: &str, attempts: u32| {
            let waited = started.elapsed();
            crate::phase_telemetry::add("operation_outcome_record_wait", waited);
            crate::phase_telemetry::attach(
                "operation_outcome_record",
                json!({
                    "operation_id": operation.id,
                    "outcome": outcome,
                    "attempts": attempts,
                    "retries": attempts.saturating_sub(1),
                    "waited_ms": waited.as_millis() as u64,
                    "journal": if journaled { "written" } else { "write_failed" },
                }),
            );
        };
        loop {
            attempts += 1;
            let remaining = budget.saturating_sub(started.elapsed());
            let attempt_started = Instant::now();
            let attempt = self.store().settle_coordinated_operation(
                &binding,
                status,
                exit_code,
                details_json,
                remaining.min(MAX_ATTEMPT_WAIT),
            );
            let disagreement = match attempt {
                Ok(OperationSettlement::Recorded(recorded)) => {
                    // Committed with a synced WAL: the journal may go.
                    if let Some(path) = &journal_path {
                        remove_journal(path);
                    }
                    finish("recorded", attempts);
                    run_release()?;
                    return Ok(RecordedOutcome {
                        operation: recorded,
                        pending: None,
                        conflict: None,
                    });
                }
                Ok(OperationSettlement::AlreadySettled(current))
                    if !outcomes_conflict(status, current.status) =>
                {
                    // Another opener replayed this journal first, or the row
                    // was reconciled to the same outcome: nothing to add.
                    if let Some(path) = &journal_path {
                        remove_journal(path);
                    }
                    finish("already_settled", attempts);
                    run_release()?;
                    return Ok(RecordedOutcome {
                        operation: current,
                        pending: None,
                        conflict: None,
                    });
                }
                Ok(OperationSettlement::AlreadySettled(current)) => (
                    current.status.as_str().to_string(),
                    "the row was already settled with another outcome".to_string(),
                ),
                Ok(OperationSettlement::Mismatch(current)) => {
                    let reason = self
                        .store()
                        .coordinated_operation_run_nonce(operation.id)
                        .ok()
                        .and_then(|nonce| binding.mismatch(&current, nonce.as_deref()))
                        .unwrap_or("run binding");
                    (
                        current.status.as_str().to_string(),
                        format!("the row is no longer this run: its {reason} differs"),
                    )
                }
                Ok(OperationSettlement::Missing) => (
                    "missing".to_string(),
                    "the operation row no longer exists".to_string(),
                ),
                Err(error) => {
                    crate::phase_telemetry::add(
                        "operation_outcome_record_attempt_failed",
                        attempt_started.elapsed(),
                    );
                    let remaining = budget.saturating_sub(started.elapsed());
                    if is_busy(&error) && !remaining.is_zero() {
                        crate::phase_telemetry::add(
                            "operation_outcome_record_retry",
                            Duration::ZERO,
                        );
                        std::thread::sleep(backoff.min(remaining));
                        backoff = (backoff * 2).min(MAX_BACKOFF);
                        continue;
                    }
                    if !journaled {
                        finish("failed", attempts);
                        run_release()?;
                        return Err(error.into());
                    }
                    finish("pending", attempts);
                    crate::phase_telemetry::add("operation_outcome_record_pending", Duration::ZERO);
                    let pending = PendingOutcomeRecord {
                        operation_id: operation.id,
                        journal_path: journal_path
                            .as_deref()
                            .map(|path| path.display().to_string())
                            .unwrap_or_default(),
                        database_error: error.to_string(),
                        attempts,
                        waited_ms: started.elapsed().as_millis() as u64,
                    };
                    return Ok(observed(Some(pending), None));
                }
            };
            // Invariant 4: report what this run observed, change nothing in
            // the database row, and keep the evidence where it is seen.
            let (recorded_status, reason) = disagreement;
            finish("conflict", attempts);
            let kept = journal_path.as_deref().and_then(|path| {
                set_aside(
                    path,
                    operation.id,
                    "conflict",
                    &reason,
                    Some(status.as_str()),
                    Some(&recorded_status),
                    (!journaled)
                        .then(|| serde_json::to_string_pretty(&journal).unwrap_or_default()),
                )
            });
            record_conflict_event(
                self,
                operation,
                status.as_str(),
                &recorded_status,
                &reason,
                "record",
            );
            run_release()?;
            return Ok(observed(
                None,
                Some(OutcomeConflict {
                    operation_id: operation.id,
                    observed_status: status.as_str().into(),
                    recorded_status,
                    reason,
                    journal_path: kept.map(|path| path.display().to_string()),
                }),
            ));
        }
    }
}
