//! Counting commits on each side.

use super::*;

impl GitRepo {
    /// Commits on HEAD that are not reachable from `base` — cleanup
    /// refuses to remove a worktree whose work was never merged.
    pub fn unmerged_commit_count(&self, base: &str) -> Result<u64, GitError> {
        let count = run_git(
            &self.root,
            &["rev-list", "--count", &format!("{base}..HEAD")],
        )?;
        parse_commit_count(&count)
    }

    /// Commits reachable from `to` but not from `from`. Used by status
    /// surfaces that compare named refs instead of this checkout's HEAD.
    pub fn commit_count_between(&self, from: &str, to: &str) -> Result<u64, GitError> {
        let count = run_git(
            &self.root,
            &["rev-list", "--count", &format!("{from}..{to}")],
        )?;
        parse_commit_count(&count)
    }

    /// Commits unique to each side of a pair of revisions, respectively.
    pub(crate) fn symmetric_commit_counts(
        &self,
        left: &str,
        right: &str,
    ) -> Result<(u64, u64), GitError> {
        let counts = run_git(
            &self.root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{left}...{right}"),
            ],
        )?;
        parse_symmetric_commit_counts(&counts)
    }

    /// Non-merge commits on `head` since it forked from `target` whose patch
    /// `target` does not already carry. Zero means every change was applied
    /// to `target` under another SHA -- a rebase or cherry-pick delivery that
    /// ancestry cannot see.
    pub fn patch_unique_commit_count(&self, target: &str, head: &str) -> Result<u64, GitError> {
        let count = run_git(
            &self.root,
            &[
                "rev-list",
                "--count",
                "--right-only",
                "--cherry-pick",
                "--no-merges",
                &format!("{target}...{head}"),
            ],
        )?;
        parse_commit_count(&count)
    }
}
