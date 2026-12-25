//! How long the host has been up.

use super::*;

/// How long ago the host booted: `kern.boottime` on macOS, `btime` in
/// `/proc/stat` on Linux, unknown elsewhere or when the clock is behind it.
#[cfg(not(test))]
pub(in super::super) fn host_uptime() -> Option<Duration> {
    let boot = u64::try_from(crate::git_maintenance_lock::os_boot_unix_seconds()?).ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    now.checked_sub(boot).map(Duration::from_secs)
}

#[cfg(test)]
pub(in super::super) fn host_uptime() -> Option<Duration> {
    POST_BOOT_UPTIME_FOR_TEST.with(std::cell::Cell::get)
}

#[cfg(test)]
thread_local! {
    /// Test seam: let the worker lanes run in a test process, which has no
    /// worker environment, an ephemeral temporary repository and no
    /// installed runtime pair.
    pub(in super::super) static WORKER_LANE_GATES_OPEN_FOR_TEST: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(in super::super) type CohortIndexReadHook = Box<dyn FnOnce(&mut Broker)>;

#[cfg(test)]
thread_local! {
    /// Test seam: runs once right after the compaction lane reads the
    /// cohort index state, as another walker would between that read and
    /// the walk.
    pub(in super::super) static AFTER_COHORT_INDEX_READ_FOR_TEST: std::cell::RefCell<Option<CohortIndexReadHook>> =
        const { std::cell::RefCell::new(None) };
}
