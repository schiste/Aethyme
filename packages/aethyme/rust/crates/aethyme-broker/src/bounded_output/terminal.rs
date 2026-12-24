//! Whether the controlling terminal is ours.

use super::*;

/// How long a deadline-expired child that leads its own process group gets
/// to exit on `SIGTERM` before its whole group is sent `SIGKILL`. Git exits
/// at once on `SIGTERM`; the bound only matters for a child that ignores it.
#[cfg(unix)]
pub(super) const DEADLINE_GROUP_TERM_GRACE: Duration = Duration::from_millis(500);

/// Whether this process is the foreground process group of a controlling
/// terminal, where a child may prompt (Git's credential prompt and `ssh`
/// read `/dev/tty`). A child moved into a group of its own would be a
/// background job there and be stopped by `SIGTTIN` on that read instead of
/// prompting. Without a controlling terminal (agents, CI) or from a
/// background job, a prompt could not be answered anyway.
#[cfg(unix)]
pub(super) fn foreground_of_controlling_terminal() -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    #[cfg(test)]
    if TERMINAL_CHECK_OFF.with(std::cell::Cell::get) {
        return false;
    }
    let Ok(terminal) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOCTTY)
        .open("/dev/tty")
    else {
        return false;
    };
    // SAFETY: tcgetpgrp reads the terminal's foreground group from a valid,
    // open descriptor; getpgrp reads this process's group. Neither changes
    // any state.
    let foreground = unsafe { libc::tcgetpgrp(terminal.as_raw_fd()) };
    // SAFETY: as above.
    foreground > 0 && foreground == unsafe { libc::getpgrp() }
}

#[cfg(all(unix, test))]
thread_local! {
    static TERMINAL_CHECK_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `operation` as if this process had no controlling terminal, so a test
/// started from a terminal still exercises process-group cleanup. Applies to
/// the calling thread only.
#[cfg(all(unix, test))]
pub(crate) fn without_terminal_check<T>(operation: impl FnOnce() -> T) -> T {
    let previous = TERMINAL_CHECK_OFF.with(|off| off.replace(true));
    let result = operation();
    TERMINAL_CHECK_OFF.with(|off| off.set(previous));
    result
}

/// Poll until `pid` is absent (`ESRCH`), up to `wait`. A killed orphan is
/// reaped by its new parent shortly after it dies.
#[cfg(all(unix, test))]
pub(crate) fn process_gone_within(pid: i32, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        // SAFETY: signal zero only checks whether the process exists.
        if unsafe { libc::kill(pid, 0) } != 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
