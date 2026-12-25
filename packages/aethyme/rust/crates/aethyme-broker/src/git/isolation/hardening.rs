//! Running Git with repository hooks and helpers disabled.

use super::*;

/// A `core.hooksPath` under which no hook can exist: a path below a device
/// file is never a directory, so Git finds no executable hook there.
#[cfg(unix)]
pub(in super::super) const NO_HOOKS_PATH: &str = "/dev/null";

#[cfg(not(unix))]
pub(in super::super) const NO_HOOKS_PATH: &str = "NUL";

#[cfg(test)]
fn thread_hardened() -> bool {
    HARDENED_GIT_THREAD.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn thread_hardened() -> bool {
    false
}

/// Test hook: harden Git on this thread only, for the closure.
#[cfg(test)]
pub(crate) fn with_hardened_git_for_test<R>(f: impl FnOnce() -> R) -> R {
    let before = HARDENED_GIT_THREAD.with(|cell| cell.replace(true));
    let result = f();
    HARDENED_GIT_THREAD.with(|cell| cell.set(before));
    result
}

/// Whether Git commands in this process run hardened (see [`git_command`]).
/// Callers that can avoid a command Git hardening cannot make safe (one that
/// runs clean filters, `status`) use this to take another route.
pub(crate) fn git_is_hardened() -> bool {
    HARDENED_GIT.load(std::sync::atomic::Ordering::Relaxed) || thread_hardened()
}

/// From now on every Git command this process spawns runs with repository
/// fsmonitor, hooks and helpers disabled (see [`git_command`]). For a
/// long-lived process that reads checkouts it does not own.
pub(crate) fn harden_git_for_this_process() {
    HARDENED_GIT.store(true, std::sync::atomic::Ordering::Relaxed);
}
