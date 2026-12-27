//! The GC lock, and the foreground callers waiting for it.

use super::*;

mod acquire;
mod lock_file;
mod ownership;
mod waiter_notice;
mod waiter_yield;

#[cfg(test)]
pub(super) use lock_file::GC_LOCK_FILE_WRITE_GRACE;
use lock_file::{create_gc_lock_file, gc_lock_file_is_young};
use ownership::GC_LOCKS_HELD;
pub(crate) use ownership::{GcLock, PostCloseCleanupWake, this_process_holds_gc_lock};
use waiter_notice::GC_LOCK_WAIT_POLL;
#[cfg(test)]
pub(super) use waiter_notice::GC_LOCK_WAITERS_DIR;
pub(crate) use waiter_notice::{GC_LOCK_FOREGROUND_WAIT, GcLockWaiterNotice};
pub(super) use waiter_notice::{GC_LOCK_WAITER_NOTICE_MAX_AGE, gc_lock_waiters_dir};
pub(crate) use waiter_yield::foreground_gc_lock_waiter;
pub(super) use waiter_yield::wait_out_foreground_gc_lock_waiter;
