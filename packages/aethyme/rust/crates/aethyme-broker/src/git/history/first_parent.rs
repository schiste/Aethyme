//! First-parent ranges.

use super::*;

impl GitRepo {
    /// Earliest committer time among `commits`, Unix epoch milliseconds, in
    /// one Git process however many commits are named.
    pub fn oldest_commit_time_ms(&self, commits: &[&str]) -> Option<i64> {
        if commits.is_empty() {
            return None;
        }
        let mut args = vec!["log", "--no-walk=unsorted", "--format=%ct"];
        args.extend_from_slice(commits);
        run_git(&self.root, &args)
            .ok()?
            .lines()
            .filter_map(|seconds| seconds.trim().parse::<i64>().ok())
            .min()
            .map(|seconds| seconds * 1000)
    }

    /// First-parent commits reachable from `head` but not `excluded`,
    /// oldest first. Submission provenance uses only this layer so a
    /// broker promotion merge and its submitted second parent do not
    /// appear as two patch-identity candidates.
    pub fn first_parent_commits_excluding_oldest(
        &self,
        head: &str,
        excluded: &str,
    ) -> Result<Vec<String>, GitError> {
        Ok(run_git(
            &self.root,
            &[
                "rev-list",
                "--first-parent",
                "--reverse",
                head,
                "--not",
                excluded,
            ],
        )?
        .lines()
        .map(str::to_string)
        .collect())
    }

    /// First-parent commits reachable from `to` but not `from`, oldest
    /// first. Integration reconciliation uses this to inspect only the
    /// broker-created layer, excluding submitted heads attached as second
    /// parents of promotion merges.
    pub fn first_parent_commits_between_oldest(
        &self,
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, GitError> {
        let range = format!("{from}..{to}");
        Ok(run_git(
            &self.root,
            &["rev-list", "--first-parent", "--reverse", &range],
        )?
        .lines()
        .map(str::to_string)
        .collect())
    }
}
