//! Commits no remote has.

use super::*;

impl GitRepo {
    /// Commits reachable from HEAD that no remote-tracking ref contains.
    ///
    /// Zero means every commit here exists somewhere else, so the checkout can
    /// be removed without losing history. Non-zero is the count of commits that
    /// would go with it.
    pub fn commits_not_on_any_remote(&self) -> Result<usize, GitError> {
        let count = run_git(
            &self.root,
            &["rev-list", "--count", "HEAD", "--not", "--remotes"],
        )?;
        parse_commit_count(&count)
    }

    /// Commits reachable from `head` that no remote-tracking ref holds, newest
    /// first. Read-only and as fresh as the last fetch or push: it answers
    /// "what exists only on this machine", not "what the remote has now".
    pub fn commits_not_on_remotes(&self, head: &str) -> Result<Vec<LoggedCommit>, GitError> {
        self.logged_commits(&[head, "--not", "--remotes"])
    }

    /// [`GitRepo::commits_not_on_remotes`] without merges and without any
    /// commit `excluded` reaches: the commits a session made itself rather
    /// than inherited from its base.
    pub fn own_commits_not_on_remotes(
        &self,
        head: &str,
        excluded: &[&str],
    ) -> Result<Vec<LoggedCommit>, GitError> {
        let mut range = vec!["--no-merges", head, "--not", "--remotes"];
        range.extend_from_slice(excluded);
        self.logged_commits(&range)
    }
}
