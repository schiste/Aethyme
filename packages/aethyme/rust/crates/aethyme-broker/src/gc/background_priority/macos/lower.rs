//! Lowering the worker's priority on macOS.

use super::*;

pub(in super::super) fn lower_current_process() -> BackgroundPriority {
    // SAFETY: plain syscall wrappers with integer arguments; `who = 0`
    // names the calling process and no memory is passed.
    let cpu_lowered =
        unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, 0, libc::PRIO_DARWIN_BG) } == 0;
    // SAFETY: as above; the call only changes this process's I/O policy.
    let io_lowered =
        unsafe { setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_PROCESS, IOPOL_THROTTLE) } == 0;
    BackgroundPriority {
        cpu_lowered,
        io_lowered,
    }
}
