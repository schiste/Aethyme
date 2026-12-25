//! Moving branch refs, comparing with what was there.

use super::*;

impl GitRepo {
    /// Compare-and-swap `refs/heads/<branch>` from exactly `from` to `to`,
    /// with a reflog entry. `core.hooksPath` points where no hook can exist,
    /// so `reference-transaction` does not run.
    pub(crate) fn swap_branch_ref(
        &self,
        branch: &str,
        from: &str,
        to: &str,
        budget: Duration,
    ) -> Result<(), GitError> {
        let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
        let reference = format!("refs/heads/{branch}");
        run_git_own_bound(
            &self.root,
            &[
                "-c",
                &hooks_off,
                "update-ref",
                "-m",
                "aethyme: fast-forward main checkout",
                &reference,
                to,
                from,
            ],
            budget,
        )?;
        Ok(())
    }

    /// Create or fast-move a local branch ref to `commit` (no checkout).
    pub fn update_branch_ref(&self, branch: &str, commit: &str) -> Result<(), GitError> {
        run_git(
            &self.root,
            &["update-ref", &format!("refs/heads/{branch}"), commit],
        )?;
        Ok(())
    }

    /// Compare-and-swap a branch ref. Reconciliation uses the expected
    /// old value so a concurrent promotion cannot be silently overwritten.
    pub fn update_branch_ref_checked(
        &self,
        branch: &str,
        commit: &str,
        expected_old: &str,
    ) -> Result<(), GitError> {
        run_git(
            &self.root,
            &[
                "update-ref",
                &format!("refs/heads/{branch}"),
                commit,
                expected_old,
            ],
        )?;
        Ok(())
    }
}
