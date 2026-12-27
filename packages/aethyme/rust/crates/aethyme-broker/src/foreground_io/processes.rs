//! Whether a marker's process is still the same one.

pub(super) fn process_start(pid: u32) -> Option<u64> {
    crate::gates::process_start_time(i32::try_from(pid).ok()?)
}

#[cfg(unix)]
pub(super) fn process_alive(pid: u32) -> bool {
    crate::blockers::process_alive(i64::from(pid))
}

#[cfg(not(unix))]
pub(super) fn process_alive(_pid: u32) -> bool {
    true
}
