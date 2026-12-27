//! Slot reservations in the queue.

use super::*;

/// What one pass over a pool found.
pub(super) enum SlotProbe {
    Acquired(ExactTreeVerificationSlot),
    /// Some slot was free, but no more than the reservations ahead.
    Deferred,
    Busy,
}

pub(super) const SLOT_RESERVATION_SUFFIX: &str = ".reservation";

static SLOT_RESERVATION_SEQUENCE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Where a pool's reservations live: the repository's gate runtime directory,
/// beside the gate owner locks, never inside a slot or a checkout.
pub(super) fn slot_reservations_directory(main_root: &Path, namespace: &str) -> PathBuf {
    crate::gates::running_dir(main_root)
        .join("slot-reservations")
        .join(namespace)
}

/// A gate's claim on the next free slot of a pool, held while it waits for a
/// slot with its host resources and owner locks already taken.
///
/// A reservation is a file holding its own `flock`: new arrivals defer to
/// every live one, and re-acquirers to the ones made before theirs (names sort
/// by creation time). A holder that dies releases the lock with its process,
/// and the next reader removes the file, so a crash never leaves a pool
/// reserved. Dropping it removes the file.
pub(crate) struct SlotReservation {
    pub(super) path: PathBuf,
    pub(super) name: String,
    pub(super) _lock: ExclusiveFileLock,
}

impl SlotReservation {
    pub(crate) fn create(main_root: &Path, namespace: &str) -> std::io::Result<Self> {
        let directory = slot_reservations_directory(main_root, namespace);
        std::fs::create_dir_all(&directory)?;
        let name = format!(
            "{:039}-{:010}-{:010}{SLOT_RESERVATION_SUFFIX}",
            crate::file_lock::host_monotonic_ns(),
            std::process::id(),
            SLOT_RESERVATION_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        );
        // Locked under a hidden name and then renamed, so no reader ever sees
        // the reservation unlocked and takes it for a dead one.
        let pending = directory.join(format!(".{name}.pending"));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&pending)?;
        let lock = match ExclusiveFileLock::try_acquire(file) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                std::fs::remove_file(&pending).ok();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "a new slot reservation was locked by someone else",
                ));
            }
            Err(error) => {
                std::fs::remove_file(&pending).ok();
                return Err(error);
            }
        };
        let path = directory.join(&name);
        if let Err(error) = std::fs::rename(&pending, &path) {
            std::fs::remove_file(&pending).ok();
            return Err(error);
        }
        Ok(Self {
            path,
            name,
            _lock: lock,
        })
    }
}

impl Drop for SlotReservation {
    fn drop(&mut self) {
        // Removed while still locked, so no reader judges it dead first.
        std::fs::remove_file(&self.path).ok();
    }
}
