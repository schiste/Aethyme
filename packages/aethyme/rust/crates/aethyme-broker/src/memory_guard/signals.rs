//! Pausing and continuing one exact process.

/// Whether `pid` is still the process that started at `start`.
pub(super) fn is_running(pid: i32, start: u64) -> bool {
    crate::gates::process_start_time(pid) == Some(start)
}

/// Pause (`stop`) or continue one process, after checking that the pid was
/// not reused.
#[cfg(unix)]
pub(super) fn signal(pid: i32, start: u64, stop: bool) -> std::io::Result<()> {
    if pid <= 1 || !is_running(pid, start) {
        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
    }
    let signal = if stop { libc::SIGSTOP } else { libc::SIGCONT };
    // SAFETY: `pid` is a positive id verified just above; a positive pid
    // addresses one process, never a group.
    if unsafe { libc::kill(pid, signal) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
pub(super) fn signal(_pid: i32, _start: u64, _stop: bool) -> std::io::Result<()> {
    Err(std::io::Error::other("signals are unsupported here"))
}
