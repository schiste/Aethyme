//! The fetched base an incident is judged against.

use super::*;

impl Broker {
    pub(super) fn base_failure_current_base(&self) -> Result<(String, String), BrokerOpError> {
        current_base(self.repo_handle())
    }
}

pub(super) fn current_base(repo: &crate::GitRepo) -> Result<(String, String), BrokerOpError> {
    // Require an actual default remote HEAD, never current-branch upstream
    // fallback. This observation is offline and only as fresh as last fetch.
    let reference = repo
        .symbolic_ref("refs/remotes/origin/HEAD")
        .filter(|value| {
            value.starts_with("refs/remotes/origin/") && value != "refs/remotes/origin/HEAD"
        })
        .ok_or_else(|| invalid("origin/HEAD must identify the fetched default branch"))?;
    let commit = repo
        .resolve_ref(&reference)
        .ok_or_else(|| invalid("fetched default branch does not resolve"))?;
    let tree = repo.commit_tree_id(&commit)?;
    Ok((commit, tree))
}
