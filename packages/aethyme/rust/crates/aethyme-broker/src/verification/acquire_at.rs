//! Trying and holding one slot.

use super::*;

impl ExactTreeVerificationSlot {
    /// Take a free slot only when more than `ahead` are free: the first
    /// `ahead` free slots are left to the reservations ahead of this caller.
    /// Free slots counted and left are locked only for the count and released
    /// untouched (their checkouts are never cleaned by a caller that does not
    /// keep them).
    pub(super) fn try_acquire_beyond(
        main_root: &Path,
        placements: &[SlotPlacement],
        ahead: usize,
    ) -> Result<SlotProbe, BrokerOpError> {
        if ahead == 0 {
            for placement in placements {
                if let Some(slot) = Self::try_acquire_at(main_root, placement.clone())? {
                    return Ok(SlotProbe::Acquired(slot));
                }
            }
            return Ok(SlotProbe::Busy);
        }
        let mut free = Vec::with_capacity(ahead + 1);
        for placement in placements {
            if let Some(lock) = Self::try_lock_at(main_root, placement)? {
                if free.len() == ahead {
                    return Ok(SlotProbe::Acquired(Self::held(main_root, placement, lock)));
                }
                free.push(lock);
            }
        }
        Ok(if free.is_empty() {
            SlotProbe::Busy
        } else {
            SlotProbe::Deferred
        })
    }

    /// Take the lock on an already chosen placement, or `None` if it is held.
    pub(super) fn try_acquire_at(
        main_root: &Path,
        placement: SlotPlacement,
    ) -> Result<Option<Self>, BrokerOpError> {
        Ok(Self::try_lock_at(main_root, &placement)?
            .map(|lock| Self::held(main_root, &placement, lock)))
    }

    /// The bare lock of a placement, or `None` if it is held. Dropping it
    /// releases the slot without touching its checkout.
    fn try_lock_at(
        main_root: &Path,
        placement: &SlotPlacement,
    ) -> Result<Option<ExclusiveFileLock>, BrokerOpError> {
        let lock_path = Self::prepare_lock_path(main_root, placement)?;
        let file = open_lock_file(&lock_path).map_err(|source| BrokerError::Io {
            path: lock_path.clone(),
            source,
        })?;
        let lock = ExclusiveFileLock::try_acquire(file).map_err(|source| BrokerError::Io {
            path: lock_path,
            source,
        })?;
        Ok(lock)
    }

    fn held(main_root: &Path, placement: &SlotPlacement, lock: ExclusiveFileLock) -> Self {
        Self {
            repository_root: main_root.to_path_buf(),
            path: placement.directory.join("slot"),
            _lock: lock,
        }
    }
}
