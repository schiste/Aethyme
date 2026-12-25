//! Raising a deleter's priority on macOS.

use super::*;

pub(in super::super) fn raise_for_trash_deleter() -> DeleterPriority {
    super::super::raise_for_trash_deleter_with(
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        |band| unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, band) } == 0,
        // SAFETY: integer-only wrapper changing only this process's policy.
        |scope, policy| unsafe { setiopolicy_np(IOPOL_TYPE_DISK, scope, policy) } == 0,
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        |nice| unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) } == 0,
    )
}

pub(in super::super) fn raise_for_retirement_lane() -> DeleterPriority {
    super::super::raise_for_retirement_lane_with(
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        |band| unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, band) } == 0,
        // SAFETY: integer-only wrapper changing only this process's policy.
        |scope, policy| unsafe { setiopolicy_np(IOPOL_TYPE_DISK, scope, policy) } == 0,
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        |nice| unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) } == 0,
    )
}

pub(in super::super) fn raise_for_scheduled_sweep(scheduled_tick: bool) -> Option<DeleterPriority> {
    super::super::raise_for_scheduled_sweep_with(
        scheduled_tick,
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        |band| unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, band) } == 0,
        // SAFETY: integer-only wrapper changing only this process's policy.
        |scope, policy| unsafe { setiopolicy_np(IOPOL_TYPE_DISK, scope, policy) } == 0,
        // SAFETY: integer-only syscall wrapper; `who = 0` is this process.
        |nice| unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) } == 0,
    )
}

pub(in super::super) fn raise_child_before_exec() {
    // SAFETY: integer-only system calls on the calling (child) process,
    // async-signal-safe between fork and exec.
    unsafe {
        libc::setpriority(
            libc::PRIO_DARWIN_PROCESS,
            0,
            super::super::TRASH_DELETER_DARWIN_BG,
        );
        setiopolicy_np(
            IOPOL_TYPE_DISK,
            super::super::TRASH_DELETER_IOPOL_SCOPE_PROCESS,
            super::super::TRASH_DELETER_IOPOL_IMPORTANT,
        );
    }
}
