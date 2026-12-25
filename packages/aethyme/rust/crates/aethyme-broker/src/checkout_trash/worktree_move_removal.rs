//! Moving a checkout into the trash.

use super::*;

/// Move `worktree`, a checkout directly inside the broker-owned pool `pool`,
/// into the pool's trash and drop its Git registration (looked up from
/// `repo`, whose Git common directory is `common_dir`).
///
/// Order: the registration and any lock are checked first (a lock anyone
/// but the broker placed refuses); environments bound to the checkout are
/// destroyed (a failure keeps everything in place); `record_pending` stores
/// the entry's row (the source directory's identity and this process) before
/// anything moves; the exclusive rename comes next, and a failure there
/// leaves the checkout exactly as it was. After a successful rename nothing
/// moves the entry back. The registration, with the broker's lock, goes last.
/// Nothing in the checkout is unlinked here.
pub(crate) fn move_worktree_to_trash(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    pool: &Path,
    worktree: &Path,
    session_id: i64,
    record_pending: &mut dyn FnMut(&Path, &str, TrashRow) -> Result<(), String>,
) -> Result<TrashedCheckout, String> {
    move_worktree_to_trash_as(
        repo,
        common_dir,
        pool,
        worktree,
        session_id,
        TrashMove::Checkout,
        record_pending,
    )
}

/// [`move_worktree_to_trash`] for an orphaned checkout: its Git registration
/// is gone, so none is looked up, locked against or removed; everything else
/// (the pool, the start reservation, environments, the identity row and the
/// exclusive rename) is the same.
pub(crate) fn move_orphan_worktree_to_trash(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    pool: &Path,
    worktree: &Path,
    session_id: i64,
    record_pending: &mut dyn FnMut(&Path, &str, TrashRow) -> Result<(), String>,
) -> Result<TrashedCheckout, String> {
    move_worktree_to_trash_as(
        repo,
        common_dir,
        pool,
        worktree,
        session_id,
        TrashMove::Orphan,
        record_pending,
    )
}

/// What [`move_worktree_to_trash_as`] moves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TrashMove {
    /// The session's registered checkout.
    Checkout,
    /// A checkout whose registration is gone.
    Orphan,
    /// A submit verification slot.
    Verification,
}

/// [`move_worktree_to_trash`] for a broker-created worktree that is not the
/// session's checkout (a submit verification slot): its row is recorded as
/// `stripped` and `verification`, so nothing reads it as the session's
/// checkout having gone into the trash, and its bytes are not counted as
/// strip.
pub(crate) fn move_verification_worktree_to_trash(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    pool: &Path,
    worktree: &Path,
    session_id: i64,
    record_pending: &mut dyn FnMut(&Path, &str, TrashRow) -> Result<(), String>,
) -> Result<TrashedCheckout, String> {
    move_worktree_to_trash_as(
        repo,
        common_dir,
        pool,
        worktree,
        session_id,
        TrashMove::Verification,
        record_pending,
    )
}
