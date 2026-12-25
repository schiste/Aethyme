//! The newest archive, for tests.

use super::*;

impl Broker {
    /// The newest recovery archive written for `session_id`, if one is found.
    #[cfg(all(test, unix))]
    pub(crate) fn newest_recovery_archive(&self, session_id: i64) -> Option<PathBuf> {
        match self.lookup_recovery_archive(session_id, None) {
            ArchiveLookup::Found(archive) => Some(archive),
            ArchiveLookup::NoneProven | ArchiveLookup::Unknown(_) => None,
        }
    }

    /// The newest operation archive written for `session_id`, if any.
    #[cfg(all(test, unix))]
    pub(crate) fn newest_operation_archive(&self, session_id: i64) -> Option<PathBuf> {
        session_archives(&self.checked_recovery_archive_roots()?, session_id, true)
            .ok()?
            .pop()
    }
}
