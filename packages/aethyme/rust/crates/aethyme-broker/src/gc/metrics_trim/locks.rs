//! Locking the metrics log.

use super::*;

/// The append lock held exclusively, or `None` when writers kept it busy;
/// closing the returned file releases it.
pub(super) fn lock_exclusive(main_root: &Path) -> io::Result<Option<File>> {
    let file = open_command_metrics_lock(main_root)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Some(file)),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < TRIM_LOCK_WAIT => {
                std::thread::sleep(LOCK_POLL);
            }
            Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

pub(super) fn wait_shared(file: &File, wait: Duration) -> bool {
    let started = Instant::now();
    loop {
        match file.try_lock_shared() {
            Ok(()) => return true,
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < wait => {
                std::thread::sleep(LOCK_POLL);
            }
            Err(_) => return false,
        }
    }
}
