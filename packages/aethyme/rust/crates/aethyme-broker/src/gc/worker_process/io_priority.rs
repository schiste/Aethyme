//! What the OS is told about a worker's disk traffic.

use super::*;

/// See `background_priority::git_child_wants_ordinary_io`.
pub(crate) fn git_child_wants_ordinary_io(io_policy: &str, keeps_inherited: bool) -> bool {
    background_priority::git_child_wants_ordinary_io(io_policy, keeps_inherited)
}

/// Set the checkout trash deleter process to unthrottled disk I/O (macOS;
/// see `background_priority::raise_for_trash_deleter`).
pub(crate) fn raise_trash_deleter_priority() -> background_priority::DeleterPriority {
    background_priority::raise_for_trash_deleter()
}

/// See `background_priority::trash_deleter_io_switch`.
pub(crate) fn trash_deleter_io_switch(
    base_policy: &str,
    yielding_now: bool,
    foreground_active: bool,
) -> Option<bool> {
    background_priority::trash_deleter_io_switch(base_policy, yielding_now, foreground_active)
}

/// See `background_priority::set_trash_deleter_io_yield`.
pub(crate) fn set_trash_deleter_io_yield(yielding: bool) -> bool {
    background_priority::set_trash_deleter_io_yield(yielding)
}
