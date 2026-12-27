//! Land a session's work the way a merged pull request does.
//!
//! Pull requests are the only landing path: a session pushes its branch, the
//! pull request merges on the provider, and the session's commits reach the
//! default branch there. The local repository learns of it only by fetching:
//! `refs/remotes/origin/<default>` moves, while the local default branch and
//! the primary checkout stay where they were until someone pulls. That fetched
//! upstream is one of the delivery targets finish, cleanup and GC judge a
//! session's work against, by ancestry for a merge commit and by content for a
//! squash.
//!
//! [`land_as_pull_request`] produces exactly that state with plain Git and no
//! provider: it gives the fixture a local bare `origin` when it has none,
//! pushes the session branch, merges it into the remote default branch from a
//! scratch clone of the remote, and fetches.

use std::path::Path;

mod branches;
mod checkout_removal;
mod git;
mod merge;
mod origin;

pub use branches::{delete_remote_branch, fetch_origin, push_branch};
pub use checkout_removal::disable_unattended_checkout_removal;
use git::git;
pub use merge::merge_on_remote;
use merge::remote_default_branch;
pub use origin::ensure_origin;

/// How the pull request merged. Landed-work detection handles both: a merge
/// commit keeps the session head reachable, a squash rewrites it and leaves
/// only the content behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeStyle {
    /// `gh pr merge --merge`: a merge commit whose second parent is the
    /// session head.
    MergeCommit,
    /// `gh pr merge --squash`: one new commit carrying the session's net
    /// change; the session head is reachable from no remote default branch.
    Squash,
}

/// Where [`ensure_origin`] creates a bare remote for a fixture that has none:
/// inside the repository's Git directory, so it is never a tracked or
/// untracked path and goes away with the fixture.
pub const FIXTURE_ORIGIN_DIR: &str = "aethyme-test-origin.git";

/// Land `branch` the pull-request way: push it, merge it into `origin`'s
/// default branch on the remote with `style`, and fetch. Returns the commit
/// that landed it (the merge commit, or the squash commit).
///
/// Afterwards `refs/remotes/origin/<default>` carries the session's work,
/// `refs/remotes/origin/HEAD` names that branch and
/// `refs/remotes/origin/<branch>` holds the session head, while the local default branch and
/// the primary checkout are unchanged: the state the broker sees after a pull
/// request merged on the provider. It records no broker state; a broker-run
/// `gh pr merge` additionally records the landing, which a test of that path
/// exercises on its own.
pub fn land_as_pull_request(repo: &Path, branch: &str, style: MergeStyle) -> String {
    let remote = ensure_origin(repo);
    push_branch(repo, branch);
    let landed = merge_on_remote(&remote, branch, style);
    fetch_origin(repo);
    // A clone records the remote's default branch as `origin/HEAD`, and
    // publication is judged against it. Whether `fetch` creates it depends on
    // the Git version, so it is set explicitly.
    git(
        repo,
        &[
            "remote",
            "set-head",
            "origin",
            &remote_default_branch(&remote),
        ],
    );
    landed
}
