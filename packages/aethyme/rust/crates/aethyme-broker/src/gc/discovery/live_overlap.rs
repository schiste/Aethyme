//! Whether a live session works in a folder.

use super::*;

/// Whether a live session works in `root` or somewhere beneath it.
///
/// Compared on canonical paths where they resolve, because a session row
/// records the path as it was given and the same directory can be spelled
/// through a symlink (`/var` and `/private/var` on macOS). A root *inside* a
/// live checkout is deliberately not an overlap: a session adopted at the main
/// checkout would otherwise shelter every repo-local worktree beneath it, and
/// removing another checkout's ignored build output touches none of its files.
pub(in super::super) fn overlaps_live_worktree(root: &Path, live_worktrees: &[PathBuf]) -> bool {
    overlaps_canonical_worktrees(root, &canonical_worktrees(live_worktrees))
}

/// `live_worktrees` resolved for [`overlaps_canonical_worktrees`]: once per
/// pass, however many roots it compares.
pub(in super::super) fn canonical_worktrees(live_worktrees: &[PathBuf]) -> Vec<PathBuf> {
    live_worktrees.iter().map(|path| canonical(path)).collect()
}

/// [`overlaps_live_worktree`] over paths [`canonical_worktrees`] resolved.
pub(in super::super) fn overlaps_canonical_worktrees(root: &Path, live: &[PathBuf]) -> bool {
    let root = canonical(root);
    live.iter().any(|live| live.starts_with(&root))
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}
