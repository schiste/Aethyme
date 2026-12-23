//! Ordinary disk priority while a process holds the database write lock.
//!
//! The detached cleanup workers run at the lowest disk priority (macOS
//! `IOPOL_THROTTLE` plus the background band, the Linux idle class). A
//! write transaction reads and writes database pages, so a throttled writer
//! on a busy disk kept every other command waiting for the lock: one held it
//! for more than 63 s while foreground pushes ran out of their 30 s wait.
//! The work under the lock is small; only its disk priority made it slow. A
//! throttled process is therefore raised to an ordinary one just before a
//! statement asks for the write lock, and lowered again once the lock is
//! released.

use crate::gc::background_priority::{
    LoweredPriority, raise_for_database_lock, restore_after_database_lock,
};

/// One connection's raise, from its first write statement to the release.
#[derive(Default)]
pub(super) struct LockPriority(std::sync::Mutex<Option<LoweredPriority>>);

impl LockPriority {
    /// Raise a throttled process once; an ordinary one is left alone.
    pub(super) fn raise(&self) {
        let Ok(mut lowered) = self.0.lock() else {
            return;
        };
        if lowered.is_none() {
            *lowered = raise_for_database_lock();
            if lowered.is_some() {
                crate::phase_telemetry::add("broker_db_lock_io_raised", std::time::Duration::ZERO);
            }
        }
    }

    /// Put the lowered priority back. Whether there was one.
    pub(super) fn restore(&self) -> bool {
        let lowered = self.0.lock().ok().and_then(|mut slot| slot.take());
        if let Some(lowered) = lowered {
            restore_after_database_lock(lowered);
        }
        lowered.is_some()
    }
}

#[cfg(test)]
mod tests;
