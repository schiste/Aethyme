//! A deleter's priority where no call is qualified.

use super::*;

pub(in super::super) fn raise_for_trash_deleter() -> DeleterPriority {
    DeleterPriority {
        io_policy: "inherited",
        darwin_bg_cleared: false,
        cpu_niced: false,
    }
}

pub(in super::super) fn raise_for_retirement_lane() -> DeleterPriority {
    raise_for_trash_deleter()
}

pub(in super::super) fn raise_for_scheduled_sweep(
    _scheduled_tick: bool,
) -> Option<DeleterPriority> {
    None
}
