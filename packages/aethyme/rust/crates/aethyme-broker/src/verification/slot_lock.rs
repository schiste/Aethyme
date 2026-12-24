//! Preparing and taking a slot's lock.

use super::*;

impl ExactTreeVerificationSlot {
    pub(super) fn prepare_lock_path(
        main_root: &Path,
        placement: &SlotPlacement,
    ) -> Result<PathBuf, BrokerOpError> {
        if let Some(reason) = &placement.blocking_refusal {
            return Err(BrokerError::Io {
                path: placement.directory.clone(),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, reason.clone()),
            }
            .into());
        }
        ensure_slot_storage_available(main_root, &placement.directory).map_err(|source| {
            BrokerError::Io {
                path: placement.directory.clone(),
                source,
            }
        })?;
        std::fs::create_dir_all(&placement.directory).map_err(|source| BrokerError::Io {
            path: placement.directory.clone(),
            source,
        })?;
        Ok(placement.directory.join("slot.lock"))
    }

    /// Take the lock on an already chosen placement.
    pub(super) fn acquire_at(
        main_root: &Path,
        placement: SlotPlacement,
    ) -> Result<Self, BrokerOpError> {
        let lock_path = Self::prepare_lock_path(main_root, &placement)?;
        let file = open_lock_file(&lock_path).map_err(|source| BrokerError::Io {
            path: lock_path.clone(),
            source,
        })?;
        // Contention blocks rather than failing, so a lock error is a broken
        // lock and never a busy one. Answering it by moving to a different
        // directory would hand one slot to two processes, so it is fatal.
        let lock = ExclusiveFileLock::acquire(file).map_err(|source| BrokerError::Io {
            path: lock_path,
            source,
        })?;
        Ok(Self {
            repository_root: main_root.to_path_buf(),
            path: placement.directory.join("slot"),
            _lock: lock,
        })
    }
}
