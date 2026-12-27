//! A worktree lock somebody else placed.

use super::*;

/// The reason a checkout's worktree lock is somebody else's protection
/// (anything but the broker's own lock), `None` when the lock is the
/// broker's, absent, or the checkout has no registration to read it from.
pub(crate) fn foreign_worktree_lock(
    repo: &crate::git::GitRepo,
    common_dir: &Path,
    worktree: &Path,
) -> Option<String> {
    let admin = registration_of(repo, common_dir, worktree).ok()?;
    match std::fs::read_to_string(admin.join("locked")) {
        Ok(reason) if reason.trim() == crate::git::BROKER_WORKTREE_LOCK_REASON => None,
        Ok(reason) => Some(reason.trim().to_owned()),
        Err(_) => None,
    }
}
