//! The default branch a push measures against, and how it is fetched.

use super::*;

/// The remote and default branch the main checkout tracks, and the commit its
/// remote-tracking ref points at.
pub(crate) struct TrackedDefault {
    pub(crate) remote: String,
    pub(crate) branch: String,
    pub(crate) tracking_ref: String,
    pub(crate) commit: String,
}

/// The one default-branch ref inspected during a session-reuse boundary.
/// `fetched` is false when the comparison used a cached tracking ref after a
/// failed or unavailable fetch; callers must not treat that cache as current
/// remote evidence.
#[derive(Debug, Clone)]
pub(crate) struct DefaultBranchRefreshEvidence {
    pub(crate) tracking_ref: String,
    pub(crate) display_ref: String,
    pub(crate) commit: Option<String>,
    pub(crate) fetched: bool,
}

/// How the broker fetches the default branch into its tracking ref (`push`,
/// `sync`, `start`).
///
/// The strict spelling holds only that tracking ref's lane, so this fetch
/// neither waits behind nor blocks other sessions' pushes and commits. It used
/// to be the plain `fetch <remote> refs/heads/<b>:<tracking ref>`, journaled
/// `not_strict_spelling` and run on the repository-wide lane on every push and
/// sync. A repository whose configuration cannot prove the footprint still
/// runs it wide, and the operation journals why. The plain spelling remains
/// only for a remote or branch name the strict profile cannot express.
pub(crate) fn default_branch_fetch_args(default: &TrackedDefault) -> Vec<String> {
    let refspec = format!("refs/heads/{}:{}", default.branch, default.tracking_ref);
    crate::operations::canonical_fetch_args(&default.remote, &default.branch)
        .filter(|args| args.last() == Some(&refspec))
        .unwrap_or_else(|| vec!["fetch".into(), default.remote.clone(), refspec])
}

pub(crate) fn tracked_default(repo: &GitRepo) -> Option<TrackedDefault> {
    let (upstream, commit) = repo.upstream_default()?;
    let (remote, branch) = upstream
        .strip_prefix("refs/remotes/")
        .unwrap_or(&upstream)
        .split_once('/')
        .filter(|(remote, branch)| !remote.is_empty() && !branch.is_empty())?;
    Some(TrackedDefault {
        remote: remote.to_string(),
        branch: branch.to_string(),
        tracking_ref: format!("refs/remotes/{remote}/{branch}"),
        commit,
    })
}

pub(super) fn refused(reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::SessionPushRefused {
        reason: reason.into(),
    }
}
