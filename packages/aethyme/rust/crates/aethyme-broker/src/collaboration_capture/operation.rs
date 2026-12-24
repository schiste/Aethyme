//! The lock and database row of one capture operation.

use super::*;

pub(crate) fn locks_dir(store: &CollaborationStore) -> PathBuf {
    store.project_dir().join("spool/capture")
}

/// Hold the operation's lock: blocking for a capture, so concurrent
/// deliveries run one after another; non-blocking for recovery.
pub(super) fn lock_operation(
    store: &CollaborationStore,
    operation_id: &OperationId,
    wait: bool,
) -> Result<Option<ExclusiveFileLock>, CaptureError> {
    let dir = locks_dir(store);
    std::fs::create_dir_all(&dir).map_err(|source| CaptureError::Io {
        path: dir.clone(),
        source,
    })?;
    crate::host_state::protect_host_state_path(&dir, true).map_err(|source| CaptureError::Io {
        path: dir.clone(),
        source,
    })?;
    let path = dir.join(format!("{}.lock", operation_id.as_str()));
    let io = |source| CaptureError::Io {
        path: path.clone(),
        source,
    };
    loop {
        let file = open_lock_file(&path).map_err(io)?;
        let held = file.try_clone().map_err(io)?;
        let lock = if wait {
            ExclusiveFileLock::acquire(file).map_err(io)?
        } else {
            match ExclusiveFileLock::try_acquire(file).map_err(io)? {
                Some(lock) => lock,
                None => return Ok(None),
            }
        };
        // The holder may have unlinked the path (allowed once the operation
        // is final) while this caller waited on the old file. A lock on an
        // inode the path no longer names excludes nobody: start again.
        if same_file(&held, &path) {
            return Ok(Some(lock));
        }
    }
}

/// Whether the open `file` is the one `path` names now.
fn same_file(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(open), Ok(named)) => open.dev() == named.dev() && open.ino() == named.ino(),
        _ => false,
    }
}

/// Hold the archive shared (see `collaboration_gc`).
pub(super) fn archive_use(
    store: &CollaborationStore,
) -> Result<crate::collaboration_gc::ArchiveUse, CaptureError> {
    crate::collaboration_gc::archive_use(store).map_err(|source| CaptureError::Io {
        path: crate::collaboration_gc::lock_path(store),
        source,
    })
}
