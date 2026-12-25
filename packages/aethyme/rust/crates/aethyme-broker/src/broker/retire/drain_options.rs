//! How one trash drain takes the deleter lock and paces itself.

use super::*;

/// The volumes (device numbers) the trash rows' entries are on, each once.
pub(super) fn trash_row_devices(rows: &crate::checkout_trash::TrashRows) -> Vec<u64> {
    let mut devices: Vec<u64> = rows
        .values()
        .flat_map(|entries| entries.values().map(|row| row.device))
        .collect();
    devices.sort_unstable();
    devices.dedup();
    devices
}

/// How one trash drain takes the deleter lock and paces itself.
#[derive(Clone, Copy)]
pub(super) struct DrainOptions {
    /// How long to wait for the host-wide deleter lock.
    pub(super) lock_wait: std::time::Duration,
    /// Stop at the first reading of critical memory pressure (the
    /// continuing catch-up lane) instead of slowing to the floor.
    pub(super) yield_on_memory_critical: bool,
    /// The host-pressure reading.
    pub(super) sample: fn() -> crate::checkout_trash::HostPressure,
    /// Deleter threads, each over its own entries and at its share of the
    /// rate (1: the sequential drain).
    pub(super) threads: u32,
}

impl Default for DrainOptions {
    fn default() -> Self {
        Self {
            lock_wait: std::time::Duration::ZERO,
            yield_on_memory_critical: false,
            sample: crate::checkout_trash::sample_host_pressure,
            threads: 1,
        }
    }
}
