//! The per-session operation lock.

use super::*;

/// Which side of the per-session command/retirement fence to acquire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionOperationLockMode {
    Shared,
    Exclusive,
}

/// A per-session operation fence. The shared lock remains close-on-exec so a
/// detached helper cannot pin a session forever. Native artifact, gate, and
/// coordinated-operation witnesses protect children after the broker parent
/// exits; retirement refuses when those inventories are unknown.
#[derive(Debug)]
pub(crate) enum SessionOperationGuard {
    Shared { _lock: SharedSessionOperationLock },
    Exclusive { _lock: ExclusiveFileLock },
}

#[derive(Debug)]
pub(crate) struct SharedSessionOperationLock {
    pub(super) _file: File,
}

/// Try to serialize one session's admitted work against abandoned retirement.
/// The lock file outlives the operation, outside any worktree it may remove;
/// `session_run_files` unlinks it, under this lock, a day after cleanup. A busy lock is an ordinary retryable refusal; path or lock
/// protocol errors remain errors and must not be interpreted as an idle
/// session.
pub(crate) fn try_acquire_session_operation_guard(
    main_root: &Path,
    session_id: i64,
    mode: SessionOperationLockMode,
) -> io::Result<Option<SessionOperationGuard>> {
    if session_id <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session operation guard requires a positive session ID",
        ));
    }
    let name = format!("session-operation-{session_id}.lock");
    let path = repository_runtime_lock_path(main_root, &name)?;
    let file = open_lock_file_nofollow(&path)?;
    match mode {
        SessionOperationLockMode::Shared => {
            match file.try_lock_shared() {
                Ok(()) => {}
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
            if repository_runtime_lock_path(main_root, &name)? != path {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "session operation lock path changed while it was acquired",
                ));
            }
            verify_named_lock_file(&path, &file)?;
            Ok(Some(SessionOperationGuard::Shared {
                _lock: SharedSessionOperationLock { _file: file },
            }))
        }
        SessionOperationLockMode::Exclusive => {
            let Some(lock) = ExclusiveFileLock::try_acquire(file)? else {
                return Ok(None);
            };
            if repository_runtime_lock_path(main_root, &name)? != path {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "session operation lock path changed while it was acquired",
                ));
            }
            verify_named_lock_file(&path, &lock.file)?;
            Ok(Some(SessionOperationGuard::Exclusive { _lock: lock }))
        }
    }
}

/// Try to take the exclusive per-session lock that keeps two `push`, `submit`
/// or `sync` invocations from catching the same session branch up at once
/// (one would abort the other's rebase). It is a different file from the shared
/// retirement fence above, so holding it never blocks that fence.
pub(crate) fn try_acquire_session_freshen_lock(
    main_root: &Path,
    session_id: i64,
) -> io::Result<Option<ExclusiveFileLock>> {
    if session_id <= 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session freshen lock requires a positive session ID",
        ));
    }
    let name = format!("session-freshen-{session_id}.lock");
    let path = repository_runtime_lock_path(main_root, &name)?;
    let file = open_lock_file_nofollow(&path)?;
    let Some(lock) = ExclusiveFileLock::try_acquire(file)? else {
        return Ok(None);
    };
    verify_named_lock_file(&path, &lock.file)?;
    Ok(Some(lock))
}

/// Whether this host supports the nonblocking per-session advisory lock used
/// by the guarded expiry protocol. Descendants are protected separately by
/// durable producer/process witnesses rather than inheriting this descriptor.
pub(crate) const fn session_operation_guard_supported() -> bool {
    cfg!(unix)
}
