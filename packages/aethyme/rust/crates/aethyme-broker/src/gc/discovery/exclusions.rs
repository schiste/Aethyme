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
