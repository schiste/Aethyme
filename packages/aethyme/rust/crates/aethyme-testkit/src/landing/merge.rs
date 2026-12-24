//! The provider's side of a pull request merge, on the bare remote.

use std::path::Path;

use super::MergeStyle;
use super::git::{git, try_git};

/// Merge `branch` into the default branch of the bare repository `remote`,
/// on the remote side, the way the provider merges a pull request. Returns
/// the remote default branch's new tip. Nothing in any local repository
/// moves; fetch to see it.
pub fn merge_on_remote(remote: &Path, branch: &str, style: MergeStyle) -> String {
    let scratch = tempfile::Builder::new()
        .prefix("aethyme-pr-merge-")
        .tempdir()
        .expect("create scratch directory");
    let clone = scratch.path().join("clone");
    git(
        scratch.path(),
        &[
            "clone",
            "-q",
            remote.to_str().expect("UTF-8 path"),
            clone.to_str().expect("UTF-8 path"),
        ],
    );
    let default = remote_default_branch(remote);
    git(
        &clone,
        &[
            "checkout",
            "-q",
            "-B",
            &default,
            &format!("origin/{default}"),
        ],
    );
    let source = format!("origin/{branch}");
    match style {
        MergeStyle::MergeCommit => {
            let message = format!("Merge pull request #1 from {branch}");
            git(&clone, &["merge", "-q", "--no-ff", "-m", &message, &source]);
        }
        MergeStyle::Squash => {
            let subject = git(&clone, &["log", "-1", "--format=%s", &source]);
            git(&clone, &["merge", "-q", "--squash", &source]);
            git(&clone, &["commit", "-q", "-m", &format!("{subject} (#1)")]);
        }
    }
    git(
        &clone,
        &[
            "push",
            "-q",
            "origin",
            &format!("HEAD:refs/heads/{default}"),
        ],
    );
    git(&clone, &["rev-parse", "HEAD"])
}

/// The default branch of the bare repository `remote`: the branch its HEAD
/// names, or `main` when HEAD names one that was never pushed (a remote
/// created without `-b`).
pub(super) fn remote_default_branch(remote: &Path) -> String {
    try_git(remote, &["symbolic-ref", "--short", "HEAD"])
        .filter(|name| {
            try_git(
                remote,
                &["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")],
            )
            .is_some()
        })
        .unwrap_or_else(|| "main".to_string())
}
