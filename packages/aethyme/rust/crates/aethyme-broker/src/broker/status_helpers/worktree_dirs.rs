//! What a directory under the worktree root is, and its size.

use super::*;

/// Whether a directory that exists is no longer a usable git worktree.
///
/// True for the remains of an interrupted `git worktree remove`: the files are
/// there, the `.git` file is there, and the gitdir it points at is not, so
/// every git command answers `not a git repository` (#165).
pub(crate) fn is_orphaned_worktree_directory(path: &Path) -> bool {
    path.exists() && GitRepo::discover(path).is_err()
}

/// Whether a directory sitting in a worktree root is the broker's own, rather
/// than something that drifted in.
///
/// The rule is the exact complement of how worktree directories are named:
/// `slugify` emits only `[a-z0-9-]` and trims leading dashes, so a session
/// worktree can never begin with a dot, while the shared state the broker
/// parks beside them -- `.cargo`, the root marker -- always does. Reporting
/// those as unaccounted-for would raise the same advisory on every healthy
/// install, which is how a warning stops being read.
///
/// The cost is that a dotted stray directory goes unreported. That is the
/// right side to err on: this lane's output is a list a human is asked to act
/// on, and a list that is wrong on every machine is worth less than a list
/// that is occasionally incomplete.
pub(in super::super) fn is_worktree_root_infrastructure(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

pub(in super::super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

pub(crate) fn directory_size_without_following_links(path: &Path) -> std::io::Result<u64> {
    crate::disk_headroom::directory_usage_without_following_links(path).map(|usage| usage.bytes)
}
