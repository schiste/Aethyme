//! Marking a foreground command.

use super::*;

thread_local! {
    /// Depth of [`ForegroundCommand`] scopes on this thread.
    static FOREGROUND_COMMAND: Cell<u32> = const { Cell::new(0) };
}

/// Marks this thread as running a broker CLI command someone waits on,
/// entered where the CLI dispatches. Inside it the `agents` view does not
/// judge stale sessions for retirement (holder, lease and process evidence,
/// then a nonblocking lifecycle claim it lost on a busy repository): it
/// counts the sessions that are due and queues the one shared detached
/// worker, which judges them under the lifecycle queue rules. Worker
/// processes are dispatched through the same entry, so a
/// [`DetachedBackgroundWorker`] scope outranks this one. Library callers
/// (tests, in-process tools) enter neither and judge inline as before.
pub(crate) struct ForegroundCommand {
    pub(super) _not_send: std::marker::PhantomData<*const ()>,
}

impl ForegroundCommand {
    pub(crate) fn enter() -> Self {
        FOREGROUND_COMMAND.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for ForegroundCommand {
    fn drop(&mut self) {
        FOREGROUND_COMMAND.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Whether session retirement may be judged inline on this thread: always in
/// a detached worker, never in a foreground CLI command.
pub(crate) fn inline_session_retirement_allowed() -> bool {
    detached_background_worker() || FOREGROUND_COMMAND.with(|depth| depth.get() == 0)
}
