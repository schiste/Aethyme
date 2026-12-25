//! Raising a trash deleter out of background priority.

use super::*;

/// Apply the trash deleter's priority through the three setters (the
/// platform calls, or recorders in tests); each returns whether it took.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn raise_for_trash_deleter_with(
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

/// Set the checkout trash deleter process (the worker's catch-up lane)
/// to unthrottled disk I/O on macOS. The worker it comes from runs at
/// `IOPOL_THROTTLE` and in the `PRIO_DARWIN_BG` band, under which XNU
/// delays every I/O while any normal-priority I/O hit the same disk
/// recently: measured on an external volume under concurrent installs,
/// the deleter got 2 to 274 unlinks a second while `rm -rf` got ~12,000
/// operations a second. The deleter is rate-paced, follows host pressure
/// and stops at critical memory pressure; the throttle is not what keeps
/// it gentle. Linux keeps the inherited idle I/O class.
pub(crate) fn raise_for_trash_deleter() -> DeleterPriority {
    platform::raise_for_trash_deleter()
}
