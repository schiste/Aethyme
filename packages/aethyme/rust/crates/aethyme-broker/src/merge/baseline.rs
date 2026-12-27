//! The commit a session's own changes start after.

use super::*;

impl BaselineRefs {
    pub(crate) fn resolve(repo: &GitRepo, main_root: &Path) -> Self {
        let upstream = repo.upstream_default().map(|(_, commit)| commit);
        let integration = if upstream.is_none() {
            let config = PromoteConfig::load(main_root);
            repo.resolve_ref(&format!("refs/heads/{}", config.branch))
        } else {
            None
        };
        Self {
            upstream,
            integration,
        }
    }
}

/// The commit a session's own changes start after.
///
/// Sessions start from the fetched default branch and their pull requests
/// merge there, so the session's merge-base with that branch is the answer,
/// one Git call. `None` when it has none locally (a shallow boundary, or
/// unrelated history); callers then use the session's recorded base.
///
/// Without a fetched default branch, the integration branch is the only local
/// base, and the session's merge-base with it is the answer.
pub(crate) fn session_baseline(checkout: &GitRepo, refs: &BaselineRefs) -> Option<String> {
    if let Some(upstream) = refs.upstream.as_deref() {
        return checkout.merge_base(upstream, "HEAD").ok();
    }
    checkout
        .merge_base(refs.integration.as_deref()?, "HEAD")
        .ok()
}
