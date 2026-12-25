//! The macOS disk I/O policy calls and reading the policy.

use super::*;

pub(super) const IOPOL_SCOPE_PROCESS_READ: libc::c_int = 0;

pub(super) const IOPOL_TYPE_DISK_READ: libc::c_int = 0;

unsafe extern "C" {
    pub(super) fn getiopolicy_np(iotype: libc::c_int, scope: libc::c_int) -> libc::c_int;
}

pub(in super::super) fn current_io_policy() -> &'static str {
    // SAFETY: integer-only wrapper reading this process's policy.
    match unsafe { getiopolicy_np(IOPOL_TYPE_DISK_READ, IOPOL_SCOPE_PROCESS_READ) } {
        0 => "default",
        1 => "important",
        2 => "passive",
        3 => "throttle",
        4 => "utility",
        5 => "standard",
        _ => "unknown",
    }
}

// `setiopolicy_np(3)` and its constants from <sys/resource.h>; the `libc`
// crate does not declare them.
pub(super) const IOPOL_TYPE_DISK: libc::c_int = 0;

pub(super) const IOPOL_SCOPE_PROCESS: libc::c_int = 0;

pub(super) const IOPOL_THROTTLE: libc::c_int = 3;

unsafe extern "C" {
    pub(super) fn setiopolicy_np(
        iotype: libc::c_int,
        scope: libc::c_int,
        policy: libc::c_int,
    ) -> libc::c_int;
}

pub(in super::super) fn set_process_io_policy(policy: libc::c_int) -> bool {
    // SAFETY: integer-only wrapper changing only this process's policy.
    unsafe { setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_PROCESS, policy) == 0 }
}
