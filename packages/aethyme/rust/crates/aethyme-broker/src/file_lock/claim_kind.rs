//! Lifecycle claim kinds and opening lock files.

use super::*;

/// Which side of the queue a lifecycle claim came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LifecycleClaimKind {
    /// A command that waits its turn in the queue (start, adopt, finish,
    /// cleanup, close, submit, gate admission, storage removal).
    Foreground,
    /// A nonblocking claim; it yields to any queued waiter unless made
    /// inside a [`ForegroundLifecycleTryClaim`] scope.
    Nonblocking,
    /// A background lane that yielded too long and is now queued with a
    /// bounded wait, so a busy queue cannot starve it.
    Promoted,
}

impl LifecycleClaimKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Foreground => "foreground",
            Self::Nonblocking => "nonblocking",
            Self::Promoted => "promoted",
        }
    }
}

/// Open (creating if needed) a lock file without truncating it.
pub(crate) fn open_lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
}

/// Acquire the cross-process lifecycle mutation claim for the primary repo.
///
/// The persistent lock lives under the primary repository's runtime state,
/// never under a checkout that an operation may remove. All guarded checkout
/// creation, adoption, and removal paths use the same file, so registering a
/// nested checkout cannot race deletion of its parent. The claim is deliberately
/// scoped to checkout creation/adoption/removal; ordinary edits, builds, and
/// submissions do not acquire it. The lock file is never unlinked: doing so
/// while another process holds it would allow a second inode at the same path.
///
/// Waits at most [`LIFECYCLE_LOCK_WAIT`], and never past an active command-scoped
/// Git deadline such as `finish --timeout`.
pub(crate) fn acquire_repository_lifecycle_lock(main_root: &Path) -> io::Result<ExclusiveFileLock> {
    let wait = crate::git::active_git_deadline().map_or(LIFECYCLE_LOCK_WAIT, |deadline| {
        LIFECYCLE_LOCK_WAIT.min(deadline.saturating_duration_since(Instant::now()))
    });
    acquire_repository_lifecycle_lock_with_wait(main_root, wait)
}
