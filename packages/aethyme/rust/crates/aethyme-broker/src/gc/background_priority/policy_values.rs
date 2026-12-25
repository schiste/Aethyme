//! The disk policy values of a trash deleter and their changes.

use super::*;

/// The macOS calls the trash deleter makes, as `(darwin background,
/// io policy scope, io policy, niceness)`: leave the background band, set
/// the process-scope disk policy to `IOPOL_IMPORTANT`, and lower CPU
/// niceness instead. Process scope because XNU computes a thread's
/// effective I/O tier as the most throttled of its own and its task's
/// policy: a thread cannot lift itself out of a throttled process, so the
/// deleter is a process of its own.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const TRASH_DELETER_DARWIN_BG: libc::c_int = 0;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const TRASH_DELETER_IOPOL_SCOPE_PROCESS: libc::c_int = 0;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const TRASH_DELETER_IOPOL_IMPORTANT: libc::c_int = 1;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const TRASH_DELETER_NICE: libc::c_int = 10;

/// The macOS process-scope disk policy the trash deleter drops to while
/// foreground work (a dependency install, a gate) writes to a volume it
/// deletes on: `IOPOL_THROTTLE`, under which XNU delays its I/O whenever
/// ordinary-priority I/O hit the same disk recently.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const TRASH_DELETER_IOPOL_THROTTLE: libc::c_int = 3;

/// Counts deliberate changes of this process's disk policy, so that a raise
/// for a database lock never undoes one made while it lasted.
pub(super) static IO_POLICY_CHANGES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

pub(super) fn note_io_policy_change(accepted: bool) -> bool {
    if accepted {
        IO_POLICY_CHANGES.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    accepted
}
