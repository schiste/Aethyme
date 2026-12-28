//! The shares of available memory each layer acts on.

/// Heavy work runs one at a time, and paused processes may continue above it.
pub(crate) const BUSY_BELOW_PCT: u32 = 30;
/// Background deletion stops and agents are told to queue.
pub(crate) const STOP_BELOW_PCT: u32 = 20;
/// New tests and builds are refused and running ones start to be paused.
pub(super) const SHORT_BELOW_PCT: u32 = 10;
/// Nothing new starts; pausing no longer waits for a second reading.
pub(crate) const EXHAUSTED_BELOW_PCT: u32 = 5;

/// The share of the host's memory that is available, in percent. `None`
/// where it cannot be read.
pub(crate) fn available_pct() -> Option<u32> {
    crate::environments::prebuild::host_memory_used_pct().map(|used| 100 - used)
}

/// `AETHYME_MEMORY_GUARD=off` turns the hook check and the watcher off.
pub(super) fn enabled() -> bool {
    std::env::var_os("AETHYME_MEMORY_GUARD").is_none_or(|value| value != "off")
}

/// Milliseconds since the epoch.
pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}
