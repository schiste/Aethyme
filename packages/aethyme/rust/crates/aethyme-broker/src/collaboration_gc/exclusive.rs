//! Exclusive use of the archive, and collection options.

use super::*;

pub(crate) struct ArchiveExclusive {
    /// Closing the file releases the lock.
    pub(super) _file: std::fs::File,
}

pub(super) fn try_exclusive(
    store: &CollaborationStore,
) -> Result<Option<ArchiveExclusive>, GcError> {
    let file = open_archive_lock(store).map_err(|source| GcError::Io {
        path: lock_path(store),
        source,
    })?;
    match file.try_lock() {
        Ok(()) => Ok(Some(ArchiveExclusive { _file: file })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(source)) => Err(GcError::Io {
            path: lock_path(store),
            source,
        }),
    }
}

/// Administrative sensitive-content purge takes the same exclusive archive
/// barrier as GC, but does not require an ordinary GC plan.
pub(crate) fn try_admin_exclusive(
    store: &CollaborationStore,
) -> Result<Option<ArchiveExclusive>, GcError> {
    try_exclusive(store)
}
