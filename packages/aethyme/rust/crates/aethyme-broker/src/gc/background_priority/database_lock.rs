//! Ordinary priority while a database lock is held.

use super::*;

/// The lowered priority [`raise_for_database_lock`] replaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoweredPriority {
    pub(super) darwin_bg: bool,
    pub(super) changes: u64,
}

#[cfg(all(test, target_os = "linux"))]
impl LoweredPriority {
    /// What restoring sets on Linux: the calling thread's idle class.
    pub(crate) const IDLE_THREAD: Self = Self {
        darwin_bg: false,
        changes: 0,
    };
}

/// Raise a throttled process (Linux: the calling thread) to an ordinary disk
/// priority while it holds the broker database's write lock. `None`, with
/// nothing changed, when it is not throttled or the platform refused.
pub(crate) fn raise_for_database_lock() -> Option<LoweredPriority> {
    if !matches!(current_io_policy(), "throttle" | "idle") {
        return None;
    }
    let changes = IO_POLICY_CHANGES.load(std::sync::atomic::Ordering::Acquire);
    platform::raise_for_database_lock().map(|darwin_bg| LoweredPriority { darwin_bg, changes })
}

/// Undo [`raise_for_database_lock`].
pub(crate) fn restore_after_database_lock(lowered: LoweredPriority) {
    if IO_POLICY_CHANGES.load(std::sync::atomic::Ordering::Acquire) == lowered.changes {
        platform::restore_after_database_lock(lowered.darwin_bg);
    }
}
