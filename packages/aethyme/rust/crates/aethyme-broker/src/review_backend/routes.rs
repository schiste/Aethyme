//! Which route and workspace a review gets.

use super::*;

impl ReviewRoutingPolicy {
    pub fn route_for(&self, review_type: &str) -> &ReviewRoute {
        self.route.get(review_type).unwrap_or(&self.default_route)
    }

    /// The declared escape for `review_type` when its backend refused with
    /// `class`, if the repository declared one.
    pub fn fallback_for(&self, review_type: &str, class: RefusalClass) -> Option<&ReviewFallback> {
        self.route_for(review_type).on_refusal.get(&class)
    }

    /// The route that should actually perform this review.
    ///
    /// `refused` is what the *previous* attempt at this exact dimension came
    /// back with, read from the ledger rather than remembered: a refusal is
    /// already a durable row, so a dispatcher that restarts between the
    /// refusal and the retry still takes the same edge (#175).
    ///
    /// Owned rather than borrowed because a fallback is not a `ReviewRoute` in
    /// the policy -- there is no `&ReviewRoute` to hand back.
    pub fn effective_route(&self, review_type: &str, refused: Option<RefusalClass>) -> ReviewRoute {
        let route = self.route_for(review_type);
        match refused.and_then(|class| route.on_refusal.get(&class)) {
            Some(fallback) => fallback.as_route(),
            None => route.clone(),
        }
    }

    /// Where a Chau7 review of `review_type` on `pull_request` runs.
    ///
    /// Derived, never stored. The workspace path *is* the identity of an
    /// in-flight review: a tab sitting in it means that review is already
    /// running, so nothing has to be persisted for the check to be correct
    /// after a restart.
    pub fn workspace(&self, repo_root: &Path, pull_request: i64, review_type: &str) -> String {
        let root = Path::new(&self.workspace_root);
        let base = if root.is_absolute() {
            root.to_path_buf()
        } else {
            repo_root.join(&self.workspace_root)
        };
        base.join(format!("pr-{pull_request}"))
            .join(sanitize_segment(review_type))
            .display()
            .to_string()
    }
}
