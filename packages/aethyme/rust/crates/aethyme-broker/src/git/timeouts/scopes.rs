//! Installing, lifting and restoring the thread's deadline.

use super::*;

struct RestoreGitDeadline(pub(super) Option<Instant>);

impl Drop for RestoreGitDeadline {
    fn drop(&mut self) {
        GIT_DEADLINE.with(|deadline| deadline.set(self.0));
    }
}

/// Apply one wall-clock deadline to all Git subprocesses run synchronously by
/// `operation`, preserving and restoring an outer deadline when nested.
pub(crate) fn with_git_deadline<T>(timeout: Duration, operation: impl FnOnce() -> T) -> T {
    let requested = Instant::now() + timeout;
    let previous = GIT_DEADLINE.with(|deadline| {
        let previous = deadline.get();
        let effective = previous.map_or(requested, |outer| outer.min(requested));
        deadline.set(Some(effective));
        previous
    });
    let _restore = RestoreGitDeadline(previous);
    operation()
}

/// Run `operation` with no command-scoped deadline, restoring the outer one
/// afterwards. For work that must not be killed halfway once started, such as
/// deleting a worktree after its session has closed.
pub(crate) fn without_git_deadline<T>(operation: impl FnOnce() -> T) -> T {
    let previous = GIT_DEADLINE.with(|deadline| deadline.replace(None));
    let _restore = RestoreGitDeadline(previous);
    operation()
}

/// Guard form of the same deadline, for an interactive report that installs
/// it for the whole command rather than one closure (#460). There is one
/// deadline per thread: a finish scope (`with_git_deadline`) and a report
/// scope (`limit_git_until`) nest by taking the earlier instant, and
/// lifting it (`without_git_deadline`) lifts both, so a mutation is never cut
/// off by whichever scope it did not lift.
pub(crate) struct GitDeadlineGuard {
    pub(in super::super) _restore: RestoreGitDeadline,
}

/// Cap Git commands on the current thread at `deadline`, keeping an earlier
/// outer deadline, until the guard is dropped.
pub(crate) fn limit_git_until(deadline: Instant) -> GitDeadlineGuard {
    let previous = GIT_DEADLINE.with(|slot| {
        let previous = slot.get();
        slot.set(Some(previous.map_or(deadline, |outer| outer.min(deadline))));
        previous
    });
    GitDeadlineGuard {
        _restore: RestoreGitDeadline(previous),
    }
}
