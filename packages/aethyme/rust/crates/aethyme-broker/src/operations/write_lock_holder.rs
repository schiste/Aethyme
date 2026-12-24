//! Recording the holder and phase of the write lock.

use super::*;

impl RepositoryWriteLock {
    /// Write who holds this exclusive lock next to its lock file, so a waiter
    /// can name a holder the operation journal does not know. Diagnostic
    /// only: a holder whose record cannot be written still holds the lock.
    pub(super) fn record_holder(
        &mut self,
        lock_path: PathBuf,
        kind: &str,
        session_id: Option<i64>,
        operation_id: Option<i64>,
    ) {
        let path = lock_holder_record_path(&lock_path);
        let record = LockHolderRecord::current(kind, session_id, operation_id, self.acquired_at_ms);
        self.holder_record = write_lock_holder_record(&path, &record)
            .ok()
            .map(|()| (path, record));
    }

    /// Say what this exclusive holder is doing now, in its holder record and
    /// in the record of the lane it nests (the common-directory lane), so a
    /// refused waiter names the phase as well as the holder. Diagnostic only,
    /// like the record itself.
    pub(crate) fn record_phase(&mut self, phase: &str) {
        let started = Instant::now();
        if let Some((path, record)) = self.holder_record.as_mut() {
            record.phase = Some(phase.to_owned());
            record.phase_started_at_ms = Some(unix_now_ms());
            crate::warn_unrecorded(
                "update a write-lock holder record's phase",
                write_lock_holder_record(path, record),
            );
        }
        if let Some(guard) = self._compatibility_guard.as_mut() {
            guard.record_phase(phase);
        }
        crate::phase_telemetry::add("lock_holder_phase_record", started.elapsed());
    }
}
