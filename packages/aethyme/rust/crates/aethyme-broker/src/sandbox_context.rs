//! Whether this process runs inside an operating-system sandbox.
//!
//! The unattended lanes (the checkout retirement lane, the snapshot backfill,
//! park) are spawned by agent commands, and on macOS a Seatbelt sandbox (a
//! Codex workspace-write session, Claude Code's sandbox) is inherited across
//! fork and exec. Such a worker can read a checkout but cannot write the
//! repository's common Git directory, where every snapshot object, ref and
//! private index lives, so it can never take the snapshot a removal needs.
//! The lanes ask [`current_process_sandboxed`] first and leave their work to
//! an unsandboxed context (the managed GC sweep service, or an operator's
//! command) instead of failing a snapshot per checkout.

/// Whether the current process is sandboxed. Evaluated once per process: a
/// process does not leave a sandbox, and the check is a system call.
#[cfg(not(test))]
pub(crate) fn current_process_sandboxed() -> bool {
    static SANDBOXED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SANDBOXED.get_or_init(detect)
}

/// Under test the answer is the thread's override (never a sandbox), so a
/// sandboxed test runner does not change what the suites exercise.
#[cfg(test)]
pub(crate) fn current_process_sandboxed() -> bool {
    OVERRIDE.with(std::cell::Cell::get).unwrap_or(false)
}

#[cfg(test)]
thread_local! {
    static OVERRIDE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Test hook: the answer of [`current_process_sandboxed`] on this thread
/// until the guard drops.
#[cfg(test)]
pub(crate) struct SandboxedOverride(Option<bool>);

#[cfg(test)]
impl SandboxedOverride {
    pub(crate) fn set(sandboxed: bool) -> Self {
        Self(OVERRIDE.with(|cell| cell.replace(Some(sandboxed))))
    }
}

#[cfg(test)]
impl Drop for SandboxedOverride {
    fn drop(&mut self) {
        OVERRIDE.with(|cell| cell.set(self.0));
    }
}

/// `sandbox_check(getpid(), NULL, SANDBOX_FILTER_NONE)` answers nonzero for a
/// process under a sandbox profile.
#[cfg(target_os = "macos")]
fn detect() -> bool {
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
fn detect() -> bool {
    false
}

/// Test hook: the real self probe, which [`current_process_sandboxed`] does
/// not run under test.
#[cfg(all(test, target_os = "macos"))]
pub(crate) fn probe_self_for_test() -> bool {
    detect()
}

/// An audit token (`audit_token_t`): eight 32-bit values naming one process
/// incarnation, pid version included, so a recycled pid is another token.
pub(crate) type AuditToken = [u32; 8];

/// Whether the process an audit token names runs under a sandbox profile, as
/// `sandbox_check_by_audit_token(token, NULL, SANDBOX_FILTER_NONE)` answers.
/// Unlike a bare pid the token cannot be satisfied by a process that reused
/// the pid. `Err` carries a stable code when the probe is missing or fails:
/// callers that guard something must treat that as "unknown" and refuse.
///
/// The symbol is looked up at run time (`dlsym`) so a system without it
/// reports `sandbox_check_unavailable` instead of failing to start.
#[cfg(target_os = "macos")]
pub(crate) fn token_sandboxed(token: &AuditToken) -> Result<bool, &'static str> {
    #[repr(C)]
    struct RawToken {
        val: [u32; 8],
    }
    type SandboxCheck =
        unsafe extern "C" fn(RawToken, *const libc::c_char, libc::c_int, ...) -> libc::c_int;
    /// `SANDBOX_FILTER_NONE` of `<sandbox.h>`.
    const SANDBOX_FILTER_NONE: libc::c_int = 0;
    // SAFETY: `dlsym` is given the default handle and a NUL-terminated name.
    let symbol =
        unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"sandbox_check_by_audit_token".as_ptr()) };
    if symbol.is_null() {
        return Err("sandbox_check_unavailable");
    }
    // SAFETY: the symbol is libsystem_sandbox's `sandbox_check_by_audit_token`,
    // declared in `<sandbox.h>` as taking an `audit_token_t` by value (a
    // struct of eight `unsigned int`) and then the variadic arguments.
    let check: SandboxCheck = unsafe { std::mem::transmute(symbol) };
    // SAFETY: the token is a plain value; a null operation with the no-filter
    // type takes no further arguments.
    match unsafe {
        check(
            RawToken { val: *token },
            std::ptr::null(),
            SANDBOX_FILTER_NONE,
        )
    } {
        0 => Ok(false),
        -1 => Err("sandbox_check_failed"),
        _ => Ok(true),
    }
}

/// Only macOS can be asked.
#[cfg(not(target_os = "macos"))]
pub(crate) fn token_sandboxed(_token: &AuditToken) -> Result<bool, &'static str> {
    Err("sandbox_check_unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real probe answers without crashing (its value depends on where
    /// the tests run), and the hook wins over it and restores itself.
    #[test]
    fn the_probe_answers_and_the_test_hook_overrides_it() {
        let _ = detect();
        assert!(!current_process_sandboxed());
        {
            let _outer = SandboxedOverride::set(true);
            assert!(current_process_sandboxed());
            {
                let _inner = SandboxedOverride::set(false);
                assert!(!current_process_sandboxed());
            }
            assert!(current_process_sandboxed());
        }
        assert!(!current_process_sandboxed());
    }
}
