//! The branches of the primary checkout.

use super::*;

/// Whether a live session was adopted on this checkout. Such a session is
/// legitimate work in the primary checkout, so nothing is said.
pub(crate) fn adopted_on(sessions: &[Session], root: &Path) -> bool {
    sessions.iter().any(|session| {
        if session.status.is_closed() {
            return false;
        }
        let worktree = Path::new(&session.worktree_path);
        let worktree = std::fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
        worktree == root
    })
}

/// The branch `HEAD` names, read from `.git/HEAD`. `None` when detached.
pub(super) fn current_branch(root: &Path) -> Option<String> {
    let head = std::fs::read_to_string(root.join(".git/HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// The default branch from `origin/HEAD` when a clone recorded it, else
/// whichever of `main` and `master` exists.
pub(super) fn default_branch(root: &Path) -> String {
    if let Ok(head) = std::fs::read_to_string(root.join(".git/refs/remotes/origin/HEAD"))
        && let Some(name) = head.trim().strip_prefix("ref: refs/remotes/origin/")
    {
        return name.to_string();
    }
    for candidate in ["main", "master"] {
        if root.join(".git/refs/heads").join(candidate).is_file() {
            return candidate.to_string();
        }
    }
    "main".to_string()
}
