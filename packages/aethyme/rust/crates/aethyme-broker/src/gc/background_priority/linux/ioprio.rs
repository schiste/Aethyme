//! The Linux I/O priority values and calls.

use super::*;

pub(in super::super) fn current_io_policy() -> &'static str {
    // SAFETY: `ioprio_get` takes two integers and touches no memory.
    let value =
        unsafe { libc::syscall(libc::SYS_ioprio_get, IOPRIO_WHO_PROCESS, 0 as libc::c_long) };
    if value < 0 {
        return "unknown";
    }
    match value >> IOPRIO_CLASS_SHIFT {
        IOPRIO_CLASS_NONE => "none",
        IOPRIO_CLASS_RT => "realtime",
        IOPRIO_CLASS_BE => "best_effort",
        IOPRIO_CLASS_IDLE => "idle",
        _ => "unknown",
    }
}

// <linux/ioprio.h>: who = process, class = idle (data ignored).
pub(super) const IOPRIO_WHO_PROCESS: libc::c_long = 1;

pub(super) const IOPRIO_CLASS_IDLE: libc::c_long = 3;

pub(super) const IOPRIO_CLASS_SHIFT: libc::c_long = 13;

/// The middle of the best-effort class: an ordinary process's default.
pub(super) const IOPRIO_BEST_EFFORT_NORMAL: libc::c_long =
    (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | 4;

pub(super) fn set_io_priority(value: libc::c_long) -> bool {
    // SAFETY: `ioprio_set` takes three integers and touches no memory;
    // `who = 0` is the calling thread.
    let result = unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0 as libc::c_long,
            value,
        )
    };
    result == 0
}
