//! Moving branches between a fixture and its `origin`.

use std::path::Path;

use super::ensure_origin;
use super::git::git;

/// Publish `branch` to `origin`, as `broker push` does: the remote gains the
/// branch and the local `refs/remotes/origin/<branch>` follows it.
pub fn push_branch(repo: &Path, branch: &str) {
    ensure_origin(repo);
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    git(repo, &["push", "-q", "origin", &refspec]);
}

/// Delete `branch` on `origin` and prune its remote-tracking ref, as a
/// provider's "delete branch on merge" does. After a squash this leaves the
/// session head on no remote ref at all, so only content can prove it landed.
pub fn delete_remote_branch(repo: &Path, branch: &str) {
    git(repo, &["push", "-q", "origin", "--delete", branch]);
    git(repo, &["fetch", "-q", "--prune", "origin"]);
}

/// Fetch `origin`, so the remote-tracking refs show what merged there.
pub fn fetch_origin(repo: &Path) {
    git(repo, &["fetch", "-q", "origin"]);
}
