//! Replaying outcome journals.

use super::*;

impl Broker {
    /// Replay every pending outcome journal (module invariant 3).
    ///
    /// `trigger` names the caller in the replayed row's details. Best effort
    /// per journal: a busy database leaves that journal for the next opener.
    pub(crate) fn replay_operation_outcome_journals(
        &mut self,
        trigger: &'static str,
    ) -> Result<OutcomeReplaySummary, BrokerOpError> {
        let mut summary = OutcomeReplaySummary::default();
        let Some(dir) = outcome_journal_dir(self.store().db_path()) else {
            return Ok(summary);
        };
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(summary),
            Err(error) => {
                return Err(BrokerOpError::Store(BrokerError::Io {
                    path: dir,
                    source: error,
                }));
            }
        };
        let mut journals: Vec<(i64, PathBuf)> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name();
                let id = journal_operation_id(name.to_str()?)?;
                Some((id, entry.path()))
            })
            .collect();
        if journals.is_empty() {
            return Ok(summary);
        }
        journals.sort();
        let _span = crate::phase_telemetry::span("operation_outcome_journal_replay");
        for (id, path) in journals {
            match self.replay_one_outcome_journal(id, &path, trigger) {
                ReplayResult::Replayed => summary.replayed += 1,
                ReplayResult::Discarded => summary.discarded += 1,
                ReplayResult::Refused => summary.refused += 1,
                ReplayResult::Conflict => summary.conflicts += 1,
                ReplayResult::Pending => summary.pending += 1,
            }
        }
        for (name, count) in [
            ("operation_outcome_journal_replayed", summary.replayed),
            ("operation_outcome_journal_discarded", summary.discarded),
            ("operation_outcome_journal_still_pending", summary.pending),
        ] {
            for _ in 0..count {
                crate::phase_telemetry::add(name, Duration::ZERO);
            }
        }
        Ok(summary)
    }

    /// Read and check `operation`'s journal against the row, without
    /// writing. `Ok` is a journal of exactly the row's current run.
    pub(super) fn matching_outcome_journal(
        &mut self,
        id: i64,
        path: &Path,
    ) -> Result<MatchedJournal, String> {
        let journal = std::fs::read(path)
            .map_err(|error| format!("unreadable journal ({error})"))
            .and_then(|bytes| {
                serde_json::from_slice::<OutcomeJournal>(&bytes)
                    .map_err(|error| format!("unreadable journal ({error})"))
            })?;
        if journal.schema != OUTCOME_JOURNAL_SCHEMA || journal.operation_id != id {
            return Err(format!(
                "schema {:?} for operation {} does not match file operation {id}",
                journal.schema, journal.operation_id
            ));
        }
        let status = match OperationStatus::parse(&journal.status) {
            Ok(status)
                if matches!(
                    status,
                    OperationStatus::Succeeded
                        | OperationStatus::Failed
                        | OperationStatus::OutcomeUnknown
                ) =>
            {
                status
            }
            _ => {
                return Err(format!(
                    "journaled status {:?} is not a final outcome",
                    journal.status
                ));
            }
        };
        let Some(row) = self
            .store()
            .coordinated_operation(id)
            .map_err(|error| format!("database read failed: {error}"))?
        else {
            return Err(format!("operation {id} does not exist"));
        };
        let nonce = self
            .store()
            .coordinated_operation_run_nonce(id)
            .map_err(|error| format!("database read failed: {error}"))?;
        if let Some(reason) = journal_mismatch(&journal, &row, nonce.as_deref()) {
            return Err(reason);
        }
        Ok(MatchedJournal {
            journal,
            status,
            row,
        })
    }

    /// Whether `operation` has a journal of exactly its current run with a
    /// definite outcome (`succeeded` or `failed`). The write-block check uses
    /// this when a replay could not write: such a row is decided, not
    /// unknown, even though its record is late.
    pub(crate) fn has_decided_outcome_journal(&mut self, operation: &CoordinatedOperation) -> bool {
        let Some(path) = outcome_journal_dir(self.store().db_path())
            .map(|dir| dir.join(journal_file_name(operation.id)))
        else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        self.matching_outcome_journal(operation.id, &path)
            .is_ok_and(|matched| {
                matches!(
                    matched.status,
                    OperationStatus::Succeeded | OperationStatus::Failed
                )
            })
    }
}
