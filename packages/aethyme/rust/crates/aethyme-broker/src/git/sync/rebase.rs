//! Rebasing, merging and aborting either.

use super::*;

impl GitRepo {
    /// Rebase this checkout onto `base`. If git stops for conflicts, the
    /// caller receives the stderr and the worktree is intentionally left
    /// in the paused rebase state for manual resolution.
    pub fn rebase_onto(&self, base: &str) -> Result<(), GitError> {
        run_git(&self.root, &["rebase", base])?;
        Ok(())
    }

    /// Merge `commit` into the checked-out branch with `message`, never
    /// opening an editor. A conflict leaves the merge in progress for the
    /// caller to abort.
    pub fn merge_commit_no_edit(&self, commit: &str, message: &str) -> Result<(), GitError> {
        run_git(&self.root, &["merge", "--no-edit", "-m", message, commit])?;
        Ok(())
    }

    /// Replay exactly `upstream..HEAD` onto `base`. Unlike a plain
    /// `git rebase <base>`, this never lets Git infer an older merge-base
    /// and accidentally include commits that predate the broker session.
    pub fn rebase_onto_range(&self, base: &str, upstream: &str) -> Result<(), GitError> {
        run_git(&self.root, &["rebase", "--onto", base, upstream])?;
        Ok(())
    }
}
