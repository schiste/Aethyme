//! Limits enforced on a running adapter: its process group and its log.

use std::path::Path;

/// Largest `adapter.log` kept; a log growing past it kills the adapter.
pub const LOG_MAX_BYTES: u64 = 1024 * 1024;

#[cfg(unix)]
pub(super) fn kill_group(pid: u32) {
    // SAFETY: killpg only sends a signal; the adapter leads its own group.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
pub(super) fn kill_group(_pid: u32) {}

/// True when `log` is larger than [`LOG_MAX_BYTES`].
pub(super) fn log_over_cap(log: &Path) -> bool {
    std::fs::metadata(log).is_ok_and(|meta| meta.len() > LOG_MAX_BYTES)
}

/// Cut `log` down to [`LOG_MAX_BYTES`] after the adapter is gone.
pub(super) fn truncate_log(log: &Path) {
    if log_over_cap(log) {
        crate::warn_unrecorded(
            "truncate the adapter log",
            std::fs::OpenOptions::new()
                .write(true)
                .open(log)
                .and_then(|file| file.set_len(LOG_MAX_BYTES)),
        );
    }
}
