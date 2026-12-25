//! Listing worktrees, once per run when asked.

use super::*;

/// Reuses one `git worktree list` per repository root on this thread until
/// dropped. Thread-local by design: a worker thread that does not enter the
/// scope lists afresh, which is slower but never wrong. Callers still verify
/// the registration they act on from the repository's `worktrees/` directory,
/// so the cached listing only ever narrows, never authorizes.
pub(crate) struct WorktreeInventoryRunScope {
    pub(in super::super) installed: bool,
}

impl WorktreeInventoryRunScope {
    pub(crate) fn enter() -> Self {
        let installed = WORKTREE_INVENTORY_RUN_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.is_none() {
                *cache = Some(std::collections::HashMap::new());
                true
            } else {
                false
            }
        });
        Self { installed }
    }
}

impl Drop for WorktreeInventoryRunScope {
    fn drop(&mut self) {
        if self.installed {
            WORKTREE_INVENTORY_RUN_CACHE.with(|cache| *cache.borrow_mut() = None);
        }
    }
}

/// Drop `worktree` from every cached listing on this thread: its
/// registration was just removed, so a later lookup in the same run must
/// not find it.
pub(crate) fn forget_cached_worktree_registration(worktree: &Path) {
    let canonical = worktree.canonicalize().ok();
    WORKTREE_INVENTORY_RUN_CACHE.with(|cache| {
        if let Some(cache) = cache.borrow_mut().as_mut() {
            for entries in cache.values_mut() {
                entries.retain(|entry| {
                    entry.path != worktree
                        && (canonical.is_none() || entry.path.canonicalize().ok() != canonical)
                });
            }
        }
    });
}

/// One entry from Git's authoritative worktree list output. Optional lock and
/// prune reasons are separate from their flags because Git permits reason-free
/// as well as reason-bearing forms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub path: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub prunable: bool,
    pub prunable_reason: Option<String>,
}
