//! Marking the detached background worker.

use super::*;

thread_local! {
    /// Depth of [`DetachedBackgroundWorker`] scopes on this thread.
    static DETACHED_BACKGROUND_WORKER: Cell<u32> = const { Cell::new(0) };
}

/// Marks this thread as a detached background worker process (the artifact,
/// cleanup and retirement worker, the managed GC sweep tick, the storage
/// worker), entered where that worker starts. Only inside it may a background
/// lane that has yielded too long queue and wait for its turn. Everywhere else
/// (inline maintenance inside `status`, `start`, `push` and every other
/// foreground command) a lane only try-claims and yields, so no user waits on
/// background work; its yields still count toward the lane's streak, so the
/// next detached pass promotes.
pub(crate) struct DetachedBackgroundWorker {
    pub(super) _not_send: std::marker::PhantomData<*const ()>,
}

impl DetachedBackgroundWorker {
    pub(crate) fn enter() -> Self {
        DETACHED_BACKGROUND_WORKER.with(|depth| depth.set(depth.get().saturating_add(1)));
        Self {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for DetachedBackgroundWorker {
    fn drop(&mut self) {
        DETACHED_BACKGROUND_WORKER.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

pub(super) fn detached_background_worker() -> bool {
    DETACHED_BACKGROUND_WORKER.with(|depth| depth.get() > 0)
}

/// Whether this thread runs inside the detached background worker, where
/// nobody waits on a short bounded retry.
pub(crate) fn in_detached_background_worker() -> bool {
    detached_background_worker()
}
