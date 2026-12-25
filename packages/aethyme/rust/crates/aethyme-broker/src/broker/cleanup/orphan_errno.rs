//! Reading and clearing errno around directory calls.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn reset_errno() {
    // SAFETY: the platform errno pointer is thread-local and valid.
    unsafe { *errno_location() = 0 };
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn current_errno() -> libc::c_int {
    // SAFETY: the platform errno pointer is thread-local and valid.
    unsafe { *errno_location() }
}

#[cfg(target_os = "linux")]
unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: this is libc's calling-thread errno pointer.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: this is libc's calling-thread errno pointer.
    unsafe { libc::__error() }
}
