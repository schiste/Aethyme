//! Scanning a worktree root for candidates.

use super::*;

/// Scan `root` for reclaimable artefacts, one level inside each worktree.
///
/// Scoped to `<root>/<worktree>/**/<artefact-dir>` and stops descending once it
/// finds one -- a `target/` inside a `target/` is already accounted for, and
/// walking into a multi-gigabyte build tree to confirm that is pure cost.
pub fn scan(root: &Path, active: &[PathBuf]) -> Vec<ReclaimCandidate> {
    scan_with_extra_directories(root, active, &[])
}

/// Scan `root` with additive configured artifact directory names.
pub fn scan_with_extra_directories(
    root: &Path,
    active: &[PathBuf],
    extras: &[String],
) -> Vec<ReclaimCandidate> {
    scan_root(root, active, extras, Sizing::Measure)
}

/// Whether a scan measures each candidate's size.
///
/// Measuring walks every file under every candidate -- a `node_modules` or a
/// `target/` holds hundreds of thousands -- and dominates a scan. A plan
/// shows the sizes an operator reviews; an apply never reports them (it
/// credits what the removal actually freed), so it skips the walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sizing {
    Measure,
    Skip,
}

/// Scan every worktree directly under `root`.
pub fn scan_root(
    root: &Path,
    active: &[PathBuf],
    extras: &[String],
    sizing: Sizing,
) -> Vec<ReclaimCandidate> {
    scan_root_within(root, active, extras, sizing, &mut || false).0
}

/// How far a whole-root candidate discovery got.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct Discovery {
    /// Every worktree under the root was walked, so the candidate list is
    /// the whole root's. A plan with `false` here cannot be applied.
    pub complete: bool,
    /// The discovery budget, or `None` when it was unbounded.
    pub budget_ms: Option<u64>,
    pub worktrees_scanned: usize,
    pub worktrees_not_scanned: usize,
    pub elapsed_ms: u64,
}

/// [`scan_root`] that stops starting new worktrees once `expired` says the
/// discovery budget is spent, and says so.
///
/// The budget is checked between worktrees, so each listed worktree's
/// candidates are complete and a worktree is either listed whole or counted
/// as not scanned. The walk inside one worktree is bounded by its depth limit
/// but not by the budget, so the real bound is the budget plus the walk of
/// the worktree in progress. Worktrees are walked in name order so a cut-off
/// plan is reproducible.
pub fn scan_root_within(
    root: &Path,
    active: &[PathBuf],
    extras: &[String],
    sizing: Sizing,
    expired: &mut dyn FnMut() -> bool,
) -> (Vec<ReclaimCandidate>, Discovery) {
    let mut found = Vec::new();
    let mut discovery = Discovery {
        complete: true,
        ..Discovery::default()
    };
    let Ok(entries) = std::fs::read_dir(root) else {
        return (found, discovery);
    };
    let mut worktrees: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        // A retired checkout's tombstone is no worktree: it holds no build
        // output, and the note in it points at saved work.
        .filter(|path| {
            let tombstone = crate::broker::is_checkout_tombstone(path);
            if tombstone {
                crate::phase_telemetry::add(
                    "reclaim_discovery_tombstone_skipped",
                    std::time::Duration::ZERO,
                );
            }
            !tombstone
        })
        .collect();
    worktrees.sort();
    for worktree in &worktrees {
        if expired() {
            discovery.complete = false;
            discovery.worktrees_not_scanned = worktrees.len() - discovery.worktrees_scanned;
            break;
        }
        found.extend(scan_worktree(worktree, active, extras, sizing));
        discovery.worktrees_scanned += 1;
    }
    found.sort_by_key(|candidate| std::cmp::Reverse(candidate.bytes));
    (found, discovery)
}
