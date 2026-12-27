//! Reading a session's scratch records.

use super::*;

impl Broker {
    /// Every recorded scratch directory of this repository.
    pub(crate) fn session_scratch_records(&self) -> ScratchRecords {
        self.meta_json(SESSION_SCRATCH_RECORDS_KEY)
    }

    /// The session's current (not replaced) record.
    pub(super) fn current_scratch_record(&self, session_id: i64) -> Option<ScratchRecord> {
        self.session_scratch_records()
            .into_values()
            .filter(|record| record.session_id == session_id && !record.superseded)
            .max_by_key(|record| record.created_ms)
    }

    /// The session's scratch directory, when one is recorded and still a
    /// directory. Read-only: never creates one.
    pub(crate) fn session_scratch_dir(&self, session_id: i64) -> Option<PathBuf> {
        let path = self.current_scratch_record(session_id)?.path();
        path.is_dir().then_some(path)
    }

    /// One session's status by its own store lookup (`Ok(None)`: no such
    /// session).
    pub(super) fn scratch_session_status(
        &self,
        session_id: i64,
    ) -> Result<Option<crate::SessionStatus>, ()> {
        match self.store_ref().session(session_id) {
            Ok(session) => Ok(Some(session.status)),
            Err(crate::BrokerError::SessionNotFound(_)) => Ok(None),
            Err(_) => Err(()),
        }
    }
}
