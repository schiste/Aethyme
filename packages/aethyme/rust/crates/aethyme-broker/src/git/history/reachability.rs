//! Commits reachable from or missing from others.

use super::*;

impl GitRepo {
    /// Every commit reachable from `head`, `head` included: one `rev-list`
    /// that answers `is_ancestor(commit, head)` for any number of commits by
    /// membership.
    pub fn reachable_commits(&self, head: &str) -> Result<Vec<String>, GitError> {
        Ok(run_git(&self.root, &["rev-list", head])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Commits reachable from `head` that none of `excluded` holds, newest
    /// first. These are what a checkout's removal would take with it.
    pub fn commits_not_on_any(
        &self,
        head: &str,
        excluded: &[String],
    ) -> Result<Vec<String>, GitError> {
        let mut args = vec!["rev-list", head, "--not"];
        args.extend(excluded.iter().map(String::as_str));
        Ok(run_git(&self.root, &args)?
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Commits reachable from `head` but not from `base`, newest first.
    pub fn commits_between(&self, base: &str, head: &str) -> Result<Vec<LoggedCommit>, GitError> {
        self.logged_commits(&[&format!("{base}..{head}")])
    }

    /// First-parent commits of `target` that `head` does not contain, and the
    /// committer time (seconds) of the oldest one.
    pub(crate) fn first_parent_missing(
        &self,
        head: &str,
        target: &str,
    ) -> Result<(u64, Option<i64>), GitError> {
        let out = run_git(
            &self.root,
            &[
                "log",
                "--first-parent",
                "--format=%ct",
                &format!("{head}..{target}"),
            ],
        )?;
        let times: Vec<i64> = out
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .collect();
        Ok((times.len() as u64, times.iter().copied().min()))
    }
}
