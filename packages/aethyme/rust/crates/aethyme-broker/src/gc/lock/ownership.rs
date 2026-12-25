//! The lock and whether this process holds it.

use super::*;

pub(crate) struct GcLock {
    pub(in super::super) path: PathBuf,
}

/// How many [`GcLock`]s this process holds right now.
pub(in super::super) static GC_LOCKS_HELD: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Whether this process holds a GC lock, so a wait it starts now would keep
/// every foreground GC-lock waiter waiting too.
pub(crate) fn this_process_holds_gc_lock() -> bool {
    GC_LOCKS_HELD.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// What waking post-close checkout cleanup did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PostCloseCleanupWake {
    /// The cleanup generation is queued (or nothing was owed).
    Queued,
    /// Another process (usually the background worker) holds the GC lock;
    /// the request stays in the outbox and the holder's reconcile queues it.
    DeferredToHolder { pid: String },
}
