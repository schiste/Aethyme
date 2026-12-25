//! What blocks or protects a root.

use super::*;

/// Name a checkout that sits where a worktree root belongs, and say what it
/// holds, so the operator can publish its work before moving or removing it.
pub(super) fn foreign_worktree_blocker(path: &Path) -> String {
    let branch = crate::git::GitRepo::discover(path)
        .ok()
        .and_then(|checkout| checkout.current_branch().ok())
        .unwrap_or_else(|| "an unknown branch".into());
    format!(
        "{} is a Git worktree on {branch} placed directly in the worktree container, not a worktree root; it is never swept. Publish any work it holds, then `git worktree move` it under its repository's root or `git worktree remove` it",
        path.display()
    )
}

pub(super) fn is_infrastructure(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

pub(super) fn is_direct_child(path: &Path, root: &Path) -> bool {
    let path = normalise(path);
    let root = normalise(root);
    path.parent() == Some(root.as_path())
}

pub(super) fn path_is_inside(root: &Path, candidate: &Path) -> bool {
    normalise(candidate).starts_with(normalise(root))
}
