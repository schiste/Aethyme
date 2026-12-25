//! The hard reset a rescue ends with.

use super::*;

impl GitRepo {
    /// Move the checked-out branch, the index and the working tree to `to`
    /// with `git reset --hard`, for the main-checkout rescue only, after its
    /// snapshot of every local change has been verified. Untracked files stay
    /// unless a path `to` writes is in the way. Runs under its own `budget`,
    /// not an enclosing command deadline; no hook runs, and submodules are not
    /// updated.
    pub(crate) fn reset_hard_for_rescue(&self, to: &str, budget: Duration) -> Result<(), GitError> {
        let hooks_off = format!("core.hooksPath={NO_HOOKS_PATH}");
        run_git_own_bound(
            &self.root,
            &[
                "-c",
                &hooks_off,
                "reset",
                "--hard",
                "--no-recurse-submodules",
                "-q",
                to,
            ],
            budget,
        )?;
        Ok(())
    }
}
