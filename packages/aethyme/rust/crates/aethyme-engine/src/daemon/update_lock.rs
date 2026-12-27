//! The client side of the daemon socket.

use super::*;

impl RuntimeUpdateLock {
    /// Try to keep an updater from switching or pruning while a runtime pair
    /// is resolved and pinned. `None` means an updater currently owns the
    /// exclusive lock.
    pub fn try_shared(managed_root: &Path) -> std::io::Result<Option<Self>> {
        Self::try_lock(managed_root, false)
    }

    /// Try to serialize an updater with runtime resolution and other updates.
    pub fn try_exclusive(managed_root: &Path) -> std::io::Result<Option<Self>> {
        Self::try_lock(managed_root, true)
    }

    pub(super) fn try_lock(managed_root: &Path, exclusive: bool) -> std::io::Result<Option<Self>> {
        use std::os::unix::fs::OpenOptionsExt;

        let expected_root = managed_root_identity(managed_root)?;
        let path = managed_root.join(RUNTIME_UPDATE_LOCK_FILENAME);
        let mut options = OpenOptions::new();
        options
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .mode(0o600);
        let file = options.open(&path)?;
        validate_update_lock_file(&path, &file)?;
        if managed_root_identity(managed_root)? != expected_root {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "managed runtime root changed while opening update lock",
            ));
        }
        let locked = if exclusive {
            match file.try_lock() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => false,
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        } else {
            match file.try_lock_shared() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => false,
                Err(std::fs::TryLockError::Error(error)) => return Err(error),
            }
        };
        if !locked {
            return Ok(None);
        }
        if managed_root_identity(managed_root)? != expected_root {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "managed runtime root changed while acquiring update lock",
            ));
        }
        validate_update_lock_file(&path, &file)?;
        Ok(Some(Self { _file: file }))
    }
}
