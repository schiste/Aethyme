//! Leaving background priority around a database lock on macOS.

use super::*;

/// Whether the process was in the background band, once it is raised.
pub(in super::super) fn raise_for_database_lock() -> Option<bool> {
    // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
    let darwin_bg = unsafe { libc::getpriority(libc::PRIO_DARWIN_PROCESS, 0) } > 0;
    if darwin_bg {
        leave_darwin_background();
    }
    if set_process_io_policy(super::super::TRASH_DELETER_IOPOL_IMPORTANT) {
        return Some(darwin_bg);
    }
    restore_after_database_lock(darwin_bg);
    None
}

pub(in super::super) fn restore_after_database_lock(darwin_bg: bool) {
    if darwin_bg {
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG) };
    }
    set_process_io_policy(IOPOL_THROTTLE);
}

pub(in super::super) fn leave_darwin_background() -> bool {
    // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
    let result = unsafe {
        libc::setpriority(
            libc::PRIO_DARWIN_PROCESS,
            0,
            super::super::TRASH_DELETER_DARWIN_BG,
        )
    };
    result == 0
}
