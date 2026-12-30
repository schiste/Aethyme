//! Counting heavy commands that hold no slot against the shared pool.

use super::readings::Reading;
use crate::resources::{HOST_BUILD_POOL, HostResourceCoordinator, publish_unqueued};
use std::collections::BTreeSet;
use std::path::Path;

/// A command below this runs beside everything else unnoticed.
const HEAVY_MIB: u64 = 1024;

/// Tell the pool how much of it the running commands use without a slot.
pub(super) fn publish(directory: &Path, readings: &[Reading], host_mib: u64, now: i64) {
    let heavy = readings.iter().any(|reading| reading.mib >= HEAVY_MIB);
    // Without the holders nothing is counted: a job must not wait for a guess.
    let units = heavy
        .then(slot_holders)
        .flatten()
        .map_or(0, |holders| units(readings, &holders, host_mib));
    crate::warn_unrecorded(
        "publish what runs outside the queue",
        publish_unqueued(directory, units, now),
    );
}

/// The units that `readings` amount to, without those that hold a slot.
pub(super) fn units(readings: &[Reading], holders: &BTreeSet<i64>, host_mib: u64) -> u32 {
    let mib: u64 = readings
        .iter()
        .filter(|reading| reading.mib >= HEAVY_MIB && !reading.queued)
        .filter(|reading| !reading.pids.iter().any(|pid| holders.contains(pid)))
        .map(|reading| reading.mib)
        .sum();
    // The pool has 6 units for the whole computer.
    u32::try_from((mib * 6).div_ceil(host_mib.max(1)).min(6)).unwrap_or(6)
}

/// The processes that hold units of the pool.
fn slot_holders() -> Option<BTreeSet<i64>> {
    let leases = HostResourceCoordinator::open_read_only_default()
        .and_then(|store| store.list(false))
        .ok()?;
    Some(
        leases
            .iter()
            .filter(|lease| lease.allocations.iter().any(|a| a.value == HOST_BUILD_POOL))
            .filter_map(|lease| lease.holder_pid.map(i64::from))
            .collect(),
    )
}
