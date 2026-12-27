//! The lifecycle locks.

use super::*;

pub(super) fn open_lock(path: &Path) -> Result<File, ViewError> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(io(path))
}

pub(super) fn lifecycle_lock_path(view_dir: &Path) -> PathBuf {
    view_dir.join(".lifecycle.lock")
}

pub(super) fn lock_lifecycle(view_dir: &Path) -> Result<File, ViewError> {
    let path = lifecycle_lock_path(view_dir);
    let file = open_lock(&path)?;
    #[cfg(test)]
    let lock_result = match file.try_lock() {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => {
            send_lifecycle_lock_event(LifecycleLockEvent::Blocked(path.clone()));
            file.lock()
        }
        Err(std::fs::TryLockError::Error(source)) => Err(source),
    };
    #[cfg(not(test))]
    let lock_result = file.lock();
    lock_result.map_err(io(&path))?;
    Ok(file)
}

pub(super) fn lock_lifecycle_shared(view_dir: &Path) -> Result<File, ViewError> {
    let path = lifecycle_lock_path(view_dir);
    let file = open_lock(&path)?;
    #[cfg(test)]
    let lock_result = match file.try_lock_shared() {
        Ok(()) => Ok(()),
        Err(std::fs::TryLockError::WouldBlock) => {
            send_lifecycle_lock_event(LifecycleLockEvent::Blocked(path.clone()));
            file.lock_shared()
        }
        Err(std::fs::TryLockError::Error(source)) => Err(source),
    };
    #[cfg(not(test))]
    let lock_result = file.lock_shared();
    lock_result.map_err(io(&path))?;
    Ok(file)
}
