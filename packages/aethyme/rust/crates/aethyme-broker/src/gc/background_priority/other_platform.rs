use super::{BackgroundPriority, DeleterPriority};

mod database_lock;
mod deleter;
mod lower;

pub(super) use database_lock::{
    leave_darwin_background, raise_for_database_lock, restore_after_database_lock,
    set_process_io_policy,
};
pub(super) use deleter::{
    raise_for_retirement_lane, raise_for_scheduled_sweep, raise_for_trash_deleter,
};
pub(super) use lower::{current_io_policy, lower_current_process};

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn raise_child_before_exec() {}
