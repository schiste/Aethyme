//! The outcome and record of a preparation.

use super::*;

impl Broker {
    /// Where a session's preparation outcome is journaled when its record in
    /// the repository cannot be written: the session's scratch directory, on
    /// the worktree's volume, retired with the session.
    fn preparation_outcome_fallback_path(&self, session_id: i64) -> Option<PathBuf> {
        self.session_scratch_dir(session_id)
            .map(|scratch| outcome_recovery::fallback_outcome_path(&scratch))
    }

    /// Write a preparation record. When the repository's record cannot be
    /// written (its disk is full, its directory unwritable), journal it in
    /// the session's scratch directory instead and succeed: the next status
    /// read reconciles it. A finished install is never discarded for want of
    /// a few KB of bookkeeping on another disk.
    pub(super) fn write_preparation_outcome(
        &self,
        session_id: i64,
        state_path: &Path,
        record: &PreparationRecord,
    ) -> Result<(), PreparationError> {
        let error = match write_record(state_path, record) {
            Ok(()) => return Ok(()),
            Err(error) => error,
        };
        let Some(fallback) = self.preparation_outcome_fallback_path(session_id) else {
            return Err(error);
        };
        match write_record(&fallback, record) {
            Ok(()) => {
                crate::phase_telemetry::add("prepare_outcome_fallback_written", Duration::ZERO);
                eprintln!(
                    "warning: could not write the preparation record ({error}); journaled it at \
                     {} instead, to be reconciled on the next read",
                    fallback.display()
                );
                Ok(())
            }
            Err(_) => Err(error),
        }
    }

    /// A session's preparation record, reconciled with its fallback journal:
    /// a journaled outcome newer than the repository's record (or one that
    /// ends the run that record still calls in progress) replaces it, and the
    /// journal is removed once the record is written.
    pub(super) fn read_preparation_record(
        &self,
        session_id: i64,
    ) -> Result<Option<PreparationRecord>, PreparationError> {
        let state_path = record_path(self.main_root(), session_id);
        let primary = read_record(&state_path);
        let Some(fallback_path) = self
            .preparation_outcome_fallback_path(session_id)
            .filter(|path| path.is_file())
        else {
            return primary;
        };
        let fallback = match read_record(&fallback_path) {
            Ok(Some(fallback)) if fallback.session_id == session_id => fallback,
            _ => return primary,
        };
        let primary = primary.ok().flatten();
        match outcome_recovery::reconcile_choice(primary.as_ref(), &fallback) {
            outcome_recovery::ReconciledRecord::Primary => {
                // Superseded by a later run's record.
                crate::warn_unrecorded(
                    "remove a superseded preparation outcome journal",
                    fs::remove_file(&fallback_path),
                );
                Ok(primary)
            }
            outcome_recovery::ReconciledRecord::Fallback => {
                if write_record(&state_path, &fallback).is_ok() {
                    crate::warn_unrecorded(
                        "remove a reconciled preparation outcome journal",
                        fs::remove_file(&fallback_path),
                    );
                    crate::phase_telemetry::add(
                        "prepare_outcome_fallback_reconciled",
                        Duration::ZERO,
                    );
                } else {
                    crate::phase_telemetry::add("prepare_outcome_fallback_read", Duration::ZERO);
                }
                Ok(Some(fallback))
            }
        }
    }
}
