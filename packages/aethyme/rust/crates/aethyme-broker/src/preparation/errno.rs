//! The errno location of a cache scan.

use super::*;

#[cfg(target_os = "linux")]
pub(super) unsafe fn shared_cache_errno_location() -> *mut libc::c_int {
    // SAFETY: libc exposes the calling thread's errno slot.
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
pub(super) unsafe fn shared_cache_errno_location() -> *mut libc::c_int {
    // SAFETY: libc exposes the calling thread's errno slot.
    unsafe { libc::__error() }
}
