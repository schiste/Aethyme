//! Ordinary I/O priority around a database lock on Linux.

use super::*;

/// Linux keeps the inherited idle class; nothing to switch.
pub(in super::super) fn set_process_io_policy(_policy: libc::c_int) -> bool {
    false
}

pub(in super::super) fn leave_darwin_background() -> bool {
    false
}

pub(in super::super) fn raise_for_database_lock() -> Option<bool> {
    set_io_priority(IOPRIO_BEST_EFFORT_NORMAL).then_some(false)
}

pub(in super::super) fn restore_after_database_lock(_darwin_bg: bool) {
    set_io_priority(IOPRIO_CLASS_IDLE << IOPRIO_CLASS_SHIFT);
}
