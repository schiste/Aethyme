//! The ways to remove a worktree.

use super::*;

impl GitRepo {
    pub fn worktree_remove(&self, worktree: &Path, force: bool) -> Result<(), GitError> {
        let _span = crate::phase_telemetry::span("worktree_remove");
        // Checked here as well as in `worktree_remove_registered`: a refusal
        // there must not fall through to the orphan removal below.
        ensure_fresh_git_verdict()?;
        self.refuse_if_start_in_progress(worktree)?;
        let Err(error) = self.worktree_remove_registered(worktree, force) else {
            return Ok(());
        };
        if !crate::broker::is_orphaned_worktree_directory(worktree) {
            // Either nothing was stranded, or the checkout is still a working
            // tree and the refusal was a real one -- a dirty worktree without
            // `force`, most often. Reporting it unchanged keeps that visible.
            return Err(error);
        }
        let outcome = crate::removal::remove_tree(worktree);
        if !outcome.removed {
            return Err(error);
        }
        // The registration may or may not still exist depending on how far the
        // original command got; prune reconciles both cases and is a no-op when
        // there is nothing stale.
        let _ = run_git(&self.root, &["worktree", "prune"]);
        Ok(())
    }

    /// Remove a worktree without recursively deleting its directory if Git refuses.
    /// Rollback callers use this after proving the worktree identity and cleanliness;
    /// any new or ambiguous contents must remain available for recovery.
    pub(crate) fn worktree_remove_without_orphan_fallback(
        &self,
        worktree: &Path,
    ) -> Result<(), GitError> {
        self.worktree_remove_registered(worktree, false)
    }
}
