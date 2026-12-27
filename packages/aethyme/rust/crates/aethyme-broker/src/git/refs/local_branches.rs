//! The local branches and what they contain.

use super::*;

impl GitRepo {
    /// Every local branch's commit, keyed by full ref name (`refs/heads/...`),
    /// from one `git for-each-ref`.
    ///
    /// For callers that would otherwise resolve one branch per session: the
    /// cleanup plan behind `broker status` visits every session ever recorded,
    /// and one `rev-parse` each made status fork hundreds of processes on a
    /// repository with a long history. `None` means the listing failed, and the
    /// caller must fall back to resolving each ref rather than read every
    /// branch as absent.
    pub fn local_branch_tips(&self) -> Option<BTreeMap<String, String>> {
        let output = run_git(
            &self.root,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads/",
            ],
        )
        .ok()?;
        Some(
            output
                .lines()
                .filter_map(|line| line.trim().split_once(' '))
                .map(|(name, oid)| (name.to_string(), oid.to_string()))
                .collect(),
        )
    }

    /// Local branches (`refs/heads/...`) whose tip is an ancestor of
    /// `commit`, in one `for-each-ref --merged` listing. `None` when Git
    /// fails.
    pub(crate) fn local_branches_merged_into(
        &self,
        commit: &str,
    ) -> Option<std::collections::BTreeSet<String>> {
        let merged = format!("--merged={commit}");
        let output = run_git(
            &self.root,
            &[
                "for-each-ref",
                &merged,
                "--format=%(refname)",
                "refs/heads/",
            ],
        )
        .ok()?;
        Some(
            output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect(),
        )
    }
}
