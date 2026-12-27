//! The priority of the retirement lane.

use super::*;

/// Apply the retirement lane's priority through the three setters (the
/// platform calls, or recorders in tests): leave the background band, set
/// the process-scope disk policy to `IOPOL_IMPORTANT` (the policy an
/// ordinary process has), and lower CPU niceness to 10.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn raise_for_retirement_lane_with(
    set_darwin_bg: impl FnOnce(libc::c_int) -> bool,
    set_io_policy: impl FnOnce(libc::c_int, libc::c_int) -> bool,
    set_nice: impl FnOnce(libc::c_int) -> bool,
) -> DeleterPriority {
    let darwin_bg_cleared = set_darwin_bg(TRASH_DELETER_DARWIN_BG);
    let io_raised = set_io_policy(
        TRASH_DELETER_IOPOL_SCOPE_PROCESS,
        TRASH_DELETER_IOPOL_IMPORTANT,
    );
    let cpu_niced = set_nice(TRASH_DELETER_NICE);
    DeleterPriority {
        io_policy: if io_raised { "important" } else { "unchanged" },
        darwin_bg_cleared,
        cpu_niced,
    }
}

/// Set the checkout retirement lane process to an ordinary process's disk
/// priority (`IOPOL_IMPORTANT`) with reduced CPU priority on macOS. Its Git
/// children inherit the policy. Under `IOPOL_STANDARD` (tier 1) every one
/// of 16 eligibility `git status` runs hit its 60 s limit on the busiest
/// repository while agents' builds (tier 0) used the same volume, and the
/// same command in an ordinary shell finished in 0.14 s and 0.36 s on two
/// of those checkouts. One Git inspection at a time per volume and the
/// host pressure pacing bound it instead. Linux keeps the inherited class.
pub(crate) fn raise_for_retirement_lane() -> DeleterPriority {
    platform::raise_for_retirement_lane()
}
