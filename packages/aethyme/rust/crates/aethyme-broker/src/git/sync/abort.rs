//! Aborting a rebase or merge.

use super::*;

impl GitRepo {
    /// Abandon a paused rebase, restoring the branch it started from.
    pub fn abort_rebase(&self) -> Result<(), GitError> {
        run_git(&self.root, &["rebase", "--abort"])?;
        Ok(())
    }

    /// Abandon a paused merge, restoring the pre-merge state.
    pub fn abort_merge(&self) -> Result<(), GitError> {
        run_git(&self.root, &["merge", "--abort"])?;
        Ok(())
    }
}
