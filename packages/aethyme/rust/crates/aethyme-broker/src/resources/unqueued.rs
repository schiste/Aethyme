//! Memory that agents' commands use without a slot.
//!
//! The memory watcher publishes it; admission to the build pool subtracts it.

use super::*;

/// The pool every heavy command on this host shares.
pub(crate) const HOST_BUILD_POOL: &str = "aethyme-host-build";

const FILE: &str = "unqueued-work.json";

/// The watcher looks every one to three seconds, so an older count means that
/// it ended.
const FRESH_MS: i64 = 15_000;

#[derive(Debug, Deserialize, Serialize)]
struct Published {
    at_ms: i64,
    units: u32,
}

thread_local! {
    /// Test seam: a scripted count instead of the host's.
    pub(crate) static UNQUEUED_OVERRIDE: std::cell::Cell<Option<u32>> =
        const { std::cell::Cell::new(None) };
}

/// Publish the count, or take it away when it is zero.
pub(crate) fn publish_unqueued(directory: &Path, units: u32, at_ms: i64) -> std::io::Result<()> {
    let path = directory.join(FILE);
    if units == 0 {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    let next = directory.join("unqueued-work.next");
    std::fs::write(&next, serde_json::to_string(&Published { at_ms, units })?)?;
    std::fs::rename(next, path)
}

/// The units of `pool` that commands outside the queue use now.
pub(super) fn unqueued_units(pool: &str) -> u32 {
    if let Some(scripted) = UNQUEUED_OVERRIDE.with(std::cell::Cell::get) {
        return scripted;
    }
    // A test must not depend on what this computer runs.
    if pool != HOST_BUILD_POOL || cfg!(test) {
        return 0;
    }
    crate::host_state::default_host_state_dir()
        .map_or(0, |directory| published_units(&directory, now_ms()))
}

/// The units of `pool` that admission may fill beside other holders.
pub(super) fn admitted_units(limit: u32, memory: MemoryAdmission, pool: &str) -> u32 {
    pressure_adjusted_limit(limit, memory).min(limit.saturating_sub(unqueued_units(pool)))
}

pub(crate) fn published_units(directory: &Path, now: i64) -> u32 {
    std::fs::read_to_string(directory.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str::<Published>(&text).ok())
        .filter(|published| (0..FRESH_MS).contains(&(now - published.at_ms)))
        .map_or(0, |published| published.units)
}
