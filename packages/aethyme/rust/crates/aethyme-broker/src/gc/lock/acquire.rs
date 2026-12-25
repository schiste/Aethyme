//! Taking the lock.

use super::*;

impl GcLock {
    pub(crate) fn acquire(main_root: &Path) -> Result<Self, BrokerOpError> {
        let path = main_root.join(".aethyme/gc.lock");
        for _ in 0..2 {
            match create_gc_lock_file(&path) {
                Ok(()) => {
                    GC_LOCKS_HELD.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let owner = std::fs::read_to_string(&path).unwrap_or_default();
                    let pid = owner.trim().parse::<i64>().ok();
                    if pid.is_some_and(crate::broker::pid_alive) {
                        return Err(BrokerOpError::GcLocked {
                            pid: owner.trim().to_owned(),
                        });
                    }
                    // A lock file without a PID that was just created belongs
                    // to a holder still writing it (an older binary creates
                    // the file before writing the PID): it is held, not stale.
                    if pid.is_none() && gc_lock_file_is_young(&path) {
                        return Err(BrokerOpError::GcLocked {
                            pid: "unknown".into(),
                        });
                    }
                    std::fs::remove_file(&path).map_err(|source| crate::BrokerError::Io {
                        path: path.clone(),
                        source,
                    })?;
                }
                Err(source) => {
                    return Err(crate::BrokerError::Io {
                        path: path.clone(),
                        source,
                    }
                    .into());
                }
            }
        }
        Err(BrokerOpError::GcLocked {
            pid: "unknown".into(),
        })
    }

    /// [`Self::acquire`], waiting up to `wait` while another live process
    /// holds the lock. While it waits it keeps a [`GcLockWaiterNotice`], so
    /// the background worker yields instead of taking the lock again.
    pub(crate) fn acquire_waiting(main_root: &Path, wait: Duration) -> Result<Self, BrokerOpError> {
        let waiting_since = Instant::now();
        let mut notice = None;
        loop {
            match Self::acquire(main_root) {
                Err(BrokerOpError::GcLocked { .. }) if waiting_since.elapsed() < wait => {
                    if notice.is_none() {
                        notice = GcLockWaiterNotice::announce(main_root);
                    }
                    std::thread::sleep(GC_LOCK_WAIT_POLL);
                }
                result => return result,
            }
        }
    }
}
