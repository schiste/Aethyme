//! What a path is, how old, and what must not be touched.

use super::*;

pub(in super::super) fn is_real_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

pub(in super::super) fn days_between(now: i64, earlier: i64) -> u32 {
    u32::try_from(now.saturating_sub(earlier) / MILLIS_PER_DAY).unwrap_or(u32::MAX)
}

/// Worktrees whose build caches a plan must not propose.
#[derive(Clone, Copy)]
pub(in super::super) struct ArtifactExclusions<'a> {
    /// Sessions already scheduled for whole-worktree removal, so the two
    /// candidate sets never double-count the same bytes.
    pub(in super::super) already_removed: &'a [i64],
    /// Checkouts live sessions work in (see [`overlaps_live_worktree`]).
    pub(in super::super) live_worktrees: &'a [PathBuf],
}

/// Whether a live session works in `root` or somewhere beneath it.
///
/// Compared on canonical paths where they resolve, because a session row
/// records the path as it was given and the same directory can be spelled
/// through a symlink (`/var` and `/private/var` on macOS). A root *inside* a
/// live checkout is deliberately not an overlap: a session adopted at the main
/// checkout would otherwise shelter every repo-local worktree beneath it, and
/// removing another checkout's ignored build output touches none of its files.
pub(in super::super) fn overlaps_live_worktree(root: &Path, live_worktrees: &[PathBuf]) -> bool {
    let canonical =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let root = canonical(root);
    live_worktrees
        .iter()
        .any(|live| canonical(live).starts_with(&root))
}
