//! Limits enforced on a running adapter.

#[cfg(unix)]
pub(super) fn kill_group(pid: u32) {
    // SAFETY: killpg only sends a signal; the adapter leads its own group.
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
pub(super) fn kill_group(_pid: u32) {}
