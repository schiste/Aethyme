//! Shared use of the archive.

use super::*;

impl ArchiveUse {
    pub(crate) fn covers(&self, store: &CollaborationStore) -> bool {
        self.project_dir == store.project_dir()
    }
}

/// Hold the archive shared, waiting while a reclamation applies.
pub fn archive_use(store: &CollaborationStore) -> std::io::Result<ArchiveUse> {
    let file = open_archive_lock(store)?;
    #[cfg(test)]
    if probe_archive_use(&file)? == Some(true) {
        return Ok(ArchiveUse {
            project_dir: store.project_dir().into(),
            _file: file,
        });
    }
    file.lock_shared()?;
    #[cfg(test)]
    report_archive_use_acquired();
    Ok(ArchiveUse {
        project_dir: store.project_dir().into(),
        _file: file,
    })
}

/// Hold an existing archive barrier shared without creating or modifying
/// peer state. This blocks exclusive reclamation while held; other shared
/// archive users may still proceed.
pub(crate) fn archive_use_read_only(store: &CollaborationStore) -> std::io::Result<ArchiveUse> {
    let file = open_existing_archive_lock_read_only(store)?;
    file.lock_shared()?;
    Ok(ArchiveUse {
        project_dir: store.project_dir().into(),
        _file: file,
    })
}

/// [`archive_use`] without waiting: `None` while a reclamation applies.
pub fn try_archive_use(store: &CollaborationStore) -> std::io::Result<Option<ArchiveUse>> {
    let file = open_archive_lock(store)?;
    match file.try_lock_shared() {
        Ok(()) => Ok(Some(ArchiveUse {
            project_dir: store.project_dir().into(),
            _file: file,
        })),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(source)) => Err(source),
    }
}
