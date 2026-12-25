//! Time Git spent removing checkouts on this thread.

use super::*;

thread_local! {
    /// Time Git spent removing checkouts on this thread since the last
    /// [`take_git_removal_time`]: the background worker credits it, and only
    /// it, against its unlink pacer.
    static GIT_REMOVAL_TIME: std::cell::Cell<Duration> =
        const { std::cell::Cell::new(Duration::ZERO) };
}

pub(super) fn note_git_removal_time(spent: Duration) {
    GIT_REMOVAL_TIME.with(|total| total.set(total.get().saturating_add(spent)));
}

/// Time Git spent removing checkouts on this thread since the last call.
pub(crate) fn take_git_removal_time() -> Duration {
    GIT_REMOVAL_TIME.with(|total| total.replace(Duration::ZERO))
}
