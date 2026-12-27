//! Paths changed between two commits.

use super::*;

impl GitRepo {
    /// Changed paths between two commits with Git's rename-aware projection.
    /// A rename is reported at its destination, preserving the lease and
    /// changed-path behavior expected by existing callers.
    pub fn changed_between(&self, from: &str, to: &str) -> Result<Vec<String>, GitError> {
        self.changed_between_with_rename_policy(from, to, "--find-renames")
    }

    /// Complete changed-path census with rename collapsing disabled. This is
    /// for content proofs that must account for both sides of a rename.
    pub(crate) fn changed_between_all_paths(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, GitError> {
        self.changed_between_with_rename_policy(from, to, "--no-renames")
    }

    /// Changed files for gate trigger evaluation. Rename collapsing is
    /// disabled so both the removed and added path can select relevant gates.
    pub fn gate_scope_changed_between(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, GitError> {
        Ok(parse_nul_paths(&run_git(
            &self.root,
            &["diff", "--name-only", "--no-renames", "-z", from, to],
        )?))
    }
}

impl GitRepo {
    /// Which of `paths` differ between two commits.
    pub(crate) fn changed_between_paths(
        &self,
        from: &str,
        to: &str,
        paths: &[String],
    ) -> Result<Vec<String>, GitError> {
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--name-only",
            "--no-ext-diff",
            from,
            to,
            "--",
        ];
        args.extend(paths.iter().map(String::as_str));
        Ok(run_git(&self.root, &args)?
            .lines()
            .map(str::to_string)
            .collect())
    }
}
