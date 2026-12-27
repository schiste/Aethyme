//! Locking a worktree and reading its lock.

use super::*;

/// Reason the broker records on worktrees it locks on a configured, possibly
/// removable root; only a lock with exactly this reason is released by it.
pub const BROKER_WORKTREE_LOCK_REASON: &str =
    "aethyme: worktree on a configured, possibly removable root";

impl GitRepo {
    /// Remove a linked worktree. `force` discards uncommitted changes —
    /// callers must have applied the dirty-check policy first.
    ///
    /// `git worktree remove` deregisters the worktree and *then* deletes the
    /// directory. When the delete aborts partway — a gitignored file appearing
    /// mid-walk is enough (#165) — the administrative half is already torn down
    /// while the files remain, and every later attempt answers
    /// `is not a working tree`. The directory becomes unrecoverable through
    /// this lane, which is how sessions ended up needing a manual `rm -rf`.
    ///
    /// So that one state is finished here instead of being handed back: delete
    /// the tree with retries, then `prune` to reconcile the registration.
    ///
    /// Recovery is gated on the worktree no longer being a git worktree at all,
    /// which is deliberately narrow. A dirty checkout that `git` refused to
    /// remove is still perfectly discoverable, so it takes the untouched error
    /// path and `force`'s meaning is preserved. The gate does mean an orphan is
    /// deleted without a dirty check -- but no dirty check exists for it: the
    /// gitdir that would answer the question is what went missing, and the
    /// alternative is a directory nothing can ever remove.
    /// Lock a worktree so `git worktree prune` -- including the automatic one
    /// `git gc` runs -- keeps its registration while its directory is
    /// unreachable, as it is when it lives on a drive that is unplugged.
    pub fn worktree_lock(&self, worktree: &Path) -> Result<(), GitError> {
        let path = worktree.to_str().unwrap_or_default();
        run_git(
            &self.root,
            &[
                "worktree",
                "lock",
                "--reason",
                BROKER_WORKTREE_LOCK_REASON,
                path,
            ],
        )
        .map(|_| ())
    }

    /// The lock reason of the worktree registered at `worktree`, if locked.
    /// Reads that one registration's `locked` file (what `git worktree list`
    /// reports) when the checkout's `.git` names a registration of this
    /// repository; only otherwise lists every worktree, which on a large
    /// repository costs seconds per removal.
    pub(in super::super) fn worktree_lock_reason(&self, worktree: &Path) -> Option<String> {
        match self.registration_lock_reason(worktree) {
            Ok(reason) => reason,
            Err(()) => self.listed_worktree_lock_reason(worktree),
        }
    }

    /// `Ok(lock reason)` from the registration the checkout's `.git` file
    /// names, when that registration is this repository's and names the
    /// checkout back; `Err(())` when that cannot be established.
    pub(crate) fn registration_lock_reason(&self, worktree: &Path) -> Result<Option<String>, ()> {
        Self::read_registration_lock(&self.registered_worktree_admin(worktree)?)
    }
}
