//! The platform's errno.

use super::*;

pub(super) fn reset_errno() {
    // SAFETY: the platform errno pointer is thread-local and valid.
    unsafe { *errno_location() = 0 };
}

pub(super) fn current_errno() -> libc::c_int {
    // SAFETY: the platform errno pointer is thread-local and valid.
    unsafe { *errno_location() }
}

#[cfg(target_os = "linux")]
pub(super) unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: this is the libc-provided pointer to the calling thread's errno.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
pub(super) unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: this is the libc-provided pointer to the calling thread's errno.
    unsafe { libc::__error() }
}
