//! Deleting a branch ref that still points where expected.

use super::*;

impl GitRepo {
    /// Delete an exact local branch only when it still names the expected
    /// object. Used to roll back a just-created session worktree if its
    /// atomic database registration loses a planned-lease race.
    pub fn delete_branch_ref_checked(&self, branch: &str, expected: &str) -> Result<(), GitError> {
        ensure_fresh_git_verdict()?;
        run_git(
            &self.root,
            &[
                "update-ref",
                "-d",
                &format!("refs/heads/{branch}"),
                expected,
            ],
        )?;
        Ok(())
    }
}
