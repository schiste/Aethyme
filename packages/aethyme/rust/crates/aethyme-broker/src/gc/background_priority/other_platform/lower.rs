//! Policy and lowering where no call is qualified.

use super::*;

pub(in super::super) fn current_io_policy() -> &'static str {
    "unknown"
}

/// No qualified call on this platform (Windows included): the worker runs
/// at normal priority and relies on the rate limit and host lock.
pub(in super::super) fn lower_current_process() -> BackgroundPriority {
    BackgroundPriority::default()
}
