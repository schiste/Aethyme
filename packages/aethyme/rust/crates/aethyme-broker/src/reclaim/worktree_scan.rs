//! Scanning one worktree.

use super::*;

/// Scan one worktree, and nothing else under its root.
///
/// A plan for one session used to scan and size the whole root and then
/// filter: with dozens of worktrees full of `node_modules`, one session's
/// plan took tens of minutes, and its apply paid the same again.
pub fn scan_worktree(
    worktree: &Path,
    active: &[PathBuf],
    extras: &[String],
    sizing: Sizing,
) -> Vec<ReclaimCandidate> {
    let mut found = Vec::new();
    let checkout = own_checkout(worktree);
    let walk = Walk {
        worktree,
        checkout: checkout.as_ref(),
        active,
        extras,
        sizing,
    };
    walk.collect(worktree, &mut found, 0);
    found.sort_by_key(|candidate| std::cmp::Reverse(candidate.bytes));
    found
}

/// The Git checkout rooted exactly at `worktree`, if there is one.
///
/// Discovery walks upward, so a directory that is not itself a checkout could
/// resolve to some enclosing repository whose ignore rules say nothing about it.
fn own_checkout(worktree: &Path) -> Option<crate::git::GitRepo> {
    let checkout = crate::git::GitRepo::discover(worktree).ok()?;
    let same = |path: &Path| std::fs::canonicalize(path).ok();
    (same(checkout.root()) == same(worktree)).then_some(checkout)
}
