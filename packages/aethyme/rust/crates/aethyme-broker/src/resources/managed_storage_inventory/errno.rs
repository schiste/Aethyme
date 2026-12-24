//! Setting and reading errno.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn set_errno(value: libc::c_int) {
    // SAFETY: the platform errno accessor returns a writable pointer to this
    // thread's errno slot, valid for the current thread.
    unsafe {
        *errno_location() = value;
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn get_errno() -> libc::c_int {
    // SAFETY: the platform errno accessor returns a readable pointer to this
    // thread's errno slot, valid for the current thread.
    unsafe { *errno_location() }
}

#[cfg(target_os = "macos")]
unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: `__error` is the macOS libc accessor for this thread's errno slot.
    unsafe { libc::__error() }
}

#[cfg(target_os = "linux")]
unsafe fn errno_location() -> *mut libc::c_int {
    // SAFETY: `__errno_location` is the Linux libc accessor for this thread's errno slot.
    unsafe { libc::__errno_location() }
}
