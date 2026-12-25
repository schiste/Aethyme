//! The listed worktrees of a repository.

use super::*;

impl GitRepo {
    /// Paths of Git-registered linked worktrees, including registrations Git
    /// marks prunable, but excluding the main checkout.
    pub fn worktree_paths(&self) -> Result<Vec<PathBuf>, GitError> {
        let inventory = self.worktree_inventory()?;
        let main = self.main_root()?;
        Ok(inventory
            .into_iter()
            .map(|entry| entry.path)
            .filter(|path| path.canonicalize().map(|p| p != main).unwrap_or(true))
            .collect())
    }

    /// All worktree registrations Git knows about, including the main checkout
    /// and entries Git marks prunable. A failed or malformed listing is an
    /// error so cleanup callers cannot mistake unknown state for no worktrees.
    pub fn worktree_inventory(&self) -> Result<Vec<GitWorktreeInfo>, GitError> {
        let started = Instant::now();
        let listing = run_git_bytes(&self.root, &["worktree", "list", "--porcelain", "-z"])?;
        let entries = parse_worktree_porcelain_z(&listing)?;
        crate::phase_telemetry::add("git_worktree_list", started.elapsed());
        Ok(entries)
    }

    /// [`Self::worktree_inventory`], listed once per run while a
    /// [`WorktreeInventoryRunScope`] is active on this thread. Only for
    /// lookups whose caller verifies what it acts on from the filesystem
    /// (a checkout's own `.git` and its admin directory), or that look up a
    /// checkout whose directory exists (Git never registers a second
    /// worktree at an existing path); a check that a branch is checked out
    /// nowhere, or that a missing checkout is unregistered, lists afresh.
    pub(crate) fn worktree_inventory_for_run(&self) -> Result<Vec<GitWorktreeInfo>, GitError> {
        let cached = WORKTREE_INVENTORY_RUN_CACHE.with(|cache| {
            cache
                .borrow()
                .as_ref()
                .map(|cache| cache.get(&self.root).cloned())
        });
        if let Some(Some(entries)) = cached {
            crate::phase_telemetry::add("git_worktree_list_reused", Duration::ZERO);
            return Ok(entries);
        }
        let entries = self.worktree_inventory()?;
        WORKTREE_INVENTORY_RUN_CACHE.with(|cache| {
            if let Some(cache) = cache.borrow_mut().as_mut() {
                cache.insert(self.root.clone(), entries.clone());
            }
        });
        Ok(entries)
    }
}
