//! The default routing policy.

use super::*;

impl ReviewFallback {
    /// The route this fallback stands in for.
    ///
    /// `on_refusal` is empty by construction, which is what stops a chain.
    pub(super) fn as_route(&self) -> ReviewRoute {
        ReviewRoute {
            backend: self.backend,
            mention: self.mention.clone(),
            instructions: self.instructions.clone(),
            on_refusal: BTreeMap::new(),
            max_concurrent: self.max_concurrent,
            stale_after_minutes: self.stale_after_minutes,
        }
    }
}

pub(super) fn default_workspace_root() -> String {
    ".aethyme/reviews".to_string()
}

impl Default for ReviewRoutingPolicy {
    fn default() -> Self {
        Self {
            schema_version: REVIEW_ROUTING_SCHEMA_VERSION,
            enabled: false,
            workspace_root: default_workspace_root(),
            default_route: ReviewRoute::default(),
            route: BTreeMap::new(),
        }
    }
}
