//! The repository write lock and its release.

use super::*;

pub(crate) struct RepositoryWriteLock {
    pub(super) file: File,
    pub(super) acquired_at: Instant,
    pub(super) acquired_at_ms: i64,
    pub(super) queue_wait_ms: i64,
    /// The holder record this exclusive holder wrote, and where; removed on
    /// drop.
    pub(super) holder_record: Option<(PathBuf, LockHolderRecord)>,
    pub(super) _compatibility_guard: Option<Box<RepositoryWriteLock>>,
}

impl RepositoryWriteLock {
    /// Try the same repository-wide lock used by coordinated Git writes,
    /// without waiting or registering a coordinated-operation row.
    ///
    /// A caller that gets `None` must proceed without assumptions protected by
    /// this lock. The guard is only for internal work that can safely fall back
    /// when a writer is already active.
    pub(super) fn try_acquire_nonblocking(
        main_root: &Path,
        repository: &str,
    ) -> Result<Option<Self>, BrokerOpError> {
        Self::try_acquire_nonblocking_mode(main_root, repository, false)
    }

    /// [`Self::try_acquire_nonblocking`], shared when `shared`: the form every
    /// narrow Git writer holds, so it excludes only exclusive (wide) holders.
    pub(super) fn try_acquire_nonblocking_mode(
        main_root: &Path,
        repository: &str,
        shared: bool,
    ) -> Result<Option<Self>, BrokerOpError> {
        let lock_mode = if shared { libc::LOCK_SH } else { libc::LOCK_EX };
        let path = repository_write_lock_path(main_root, repository);
        let file = open_repository_write_lock_file(main_root, &path)?;
        // SAFETY: `file` is a live descriptor opened above and remains owned by
        // this guard. `flock` only applies an advisory lock to that descriptor.
        let rc = unsafe { libc::flock(file.as_raw_fd(), lock_mode | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(Some(Self {
                file,
                acquired_at: Instant::now(),
                acquired_at_ms: unix_now_ms(),
                queue_wait_ms: 0,
                holder_record: None,
                _compatibility_guard: None,
            }));
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Ok(None);
        }
        Err(BrokerOpError::OperationIo {
            path,
            source: error,
        })
    }
}

impl Drop for RepositoryWriteLock {
    fn drop(&mut self) {
        // Still holding the lock, so no later holder's record is removed.
        if let Some((path, _)) = self.holder_record.take() {
            crate::warn_unrecorded(
                "remove a write-lock holder record",
                std::fs::remove_file(&path).or_else(|error| {
                    if error.kind() == std::io::ErrorKind::NotFound {
                        Ok(())
                    } else {
                        Err(error)
                    }
                }),
            );
        }
        // SAFETY: `self.file` is still owned by `self` for the duration of
        // `drop`, so the descriptor is valid. `flock` takes it by value and
        // dereferences nothing. Discarding the result is deliberate: an
        // unlock failure cannot be acted on here, and the descriptor closes
        // on drop anyway, which releases the lock.
        let _ = unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}
