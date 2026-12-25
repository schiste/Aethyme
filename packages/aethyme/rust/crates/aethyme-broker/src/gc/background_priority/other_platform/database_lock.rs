//! Database-lock priority where no call is qualified.

use super::*;

pub(in super::super) fn set_process_io_policy(_policy: libc::c_int) -> bool {
    false
}

pub(in super::super) fn raise_for_database_lock() -> Option<bool> {
    None
}

pub(in super::super) fn restore_after_database_lock(_darwin_bg: bool) {}

pub(in super::super) fn leave_darwin_background() -> bool {
    false
}
