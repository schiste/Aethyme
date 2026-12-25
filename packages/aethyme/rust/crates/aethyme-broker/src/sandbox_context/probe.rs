//! Asking the platform whether this process is sandboxed.

/// `sandbox_check(getpid(), NULL, SANDBOX_FILTER_NONE)` answers nonzero for a
/// process under a sandbox profile.
#[cfg(target_os = "macos")]
pub(super) fn detect() -> bool {
    unsafe extern "C" {
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            filter_type: libc::c_int,
            ...
        ) -> libc::c_int;
    }
    /// `SANDBOX_FILTER_NONE` of `<sandbox.h>`.
    const SANDBOX_FILTER_NONE: libc::c_int = 0;
    // SAFETY: `sandbox_check` reads the profile state of the pid it is given
    // (this process); a null operation with the no-filter type takes no
    // further arguments.
    unsafe { sandbox_check(libc::getpid(), std::ptr::null(), SANDBOX_FILTER_NONE) != 0 }
}

/// Only macOS is probed; elsewhere the lanes run as before.
#[cfg(not(target_os = "macos"))]
pub(super) fn detect() -> bool {
    false
}

/// Test hook: the real self probe, which [`current_process_sandboxed`] does
/// not run under test.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn probe_self_for_test() -> bool {
    detect()
}
