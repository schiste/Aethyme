//! The shared file lock.

use super::*;

/// A shared lock held on an open file until the guard drops.
#[derive(Debug)]
pub(crate) struct SharedFileLock {
    pub(super) file: File,
}

impl SharedFileLock {
    /// Lock `file` shared without waiting; `None` when an exclusive user holds it.
    pub(crate) fn try_acquire(file: File) -> io::Result<Option<Self>> {
        match file.try_lock_shared() {
            Ok(()) => Ok(Some(Self { file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

impl Drop for SharedFileLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
