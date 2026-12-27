//! Lowering the worker's priority on Linux.

use super::*;

pub(super) const IOPRIO_CLASS_NONE: libc::c_long = 0;

pub(super) const IOPRIO_CLASS_RT: libc::c_long = 1;

pub(super) const IOPRIO_CLASS_BE: libc::c_long = 2;

pub(in super::super) fn lower_current_process() -> BackgroundPriority {
    // SAFETY: integer-only syscall wrapper; `who = 0` is the caller.
    let nice = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) } == 0;
    // SAFETY: `param` is a zero-initialised, properly aligned value that
    // outlives the call; SCHED_IDLE requires priority 0.
    let idle = unsafe {
        let param: libc::sched_param = std::mem::zeroed();
        libc::sched_setscheduler(0, libc::SCHED_IDLE, &param)
    } == 0;
    // SAFETY: `ioprio_set` takes three integers and touches no memory.
    let io_lowered = unsafe {
        libc::syscall(
            libc::SYS_ioprio_set,
            IOPRIO_WHO_PROCESS,
            0 as libc::c_long,
            IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT,
        )
    } == 0;
    BackgroundPriority {
        cpu_lowered: nice || idle,
        io_lowered,
    }
}
