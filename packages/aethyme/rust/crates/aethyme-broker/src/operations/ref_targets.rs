//! Refs a gh command changes.

use super::*;

/// Branch names a destructive command deletes or rewrites, as a session
/// records them (`agent/<slug>`, no `refs/heads/`). Over-inclusive on
/// purpose: a name that matches no live session's branch refuses nothing.
/// Branches a gh command may touch, split by what it does to them.
#[derive(Debug, Default)]
pub(super) struct GhRefTargets {
    /// Deleted, force-updated or rebased (a merge's head, `update-branch`,
    /// an API ref delete).
    pub(super) rewrite: Vec<String>,
    /// Only advanced (a merge's base, a PR's chosen base).
    pub(super) advance: Vec<String>,
    pub(super) acceptance_candidate: Option<(String, PullRequestRefs)>,
}

impl GhRefTargets {
    pub(super) fn rewrite(rewrite: Vec<String>) -> Self {
        Self {
            rewrite,
            advance: Vec::new(),
            acceptance_candidate: None,
        }
    }

    pub(super) fn advance(advance: Vec<String>) -> Self {
        Self {
            rewrite: Vec::new(),
            advance,
            acceptance_candidate: None,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rewrite.is_empty() && self.advance.is_empty()
    }
}

pub(super) fn destructive_branch_targets(
    provider: OperationProvider,
    args: &[String],
) -> Vec<String> {
    match provider {
        OperationProvider::Git => git_destructive_branch_targets(args),
        // gh commands are analyzed fail-closed by `gh_ref_guard`, which the
        // guard consults directly.
        OperationProvider::Github => Vec::new(),
    }
}
