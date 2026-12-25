//! What a deleter's priority is on Linux.

use super::*;

/// Linux keeps the idle I/O class it inherited: the measured
/// starvation was macOS throttling.
pub(in super::super) fn raise_for_trash_deleter() -> DeleterPriority {
    DeleterPriority {
        io_policy: "inherited",
        darwin_bg_cleared: false,
        cpu_niced: false,
    }
}

/// As for the trash deleter: the inherited class.
pub(in super::super) fn raise_for_retirement_lane() -> DeleterPriority {
    raise_for_trash_deleter()
}

/// The scheduled tick runs only on macOS; elsewhere nothing changes.
pub(in super::super) fn raise_for_scheduled_sweep(
    _scheduled_tick: bool,
) -> Option<DeleterPriority> {
    None
}

/// Linux keeps the inherited class (the throttle measured was macOS's).
pub(in super::super) fn raise_child_before_exec() {}
