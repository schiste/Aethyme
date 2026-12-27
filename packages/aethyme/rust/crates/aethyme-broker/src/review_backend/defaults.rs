//! The values routes and routing have when unset.

use super::*;

pub(super) fn default_max_concurrent() -> u32 {
    2
}

pub(super) fn default_stale_after_minutes() -> u32 {
    6 * 60
}

impl Default for ReviewRoute {
    fn default() -> Self {
        // Recording is the only backend that cannot surprise an operator with a
        // process or a comment, so it is what an unconfigured type gets.
        Self {
            backend: ReviewBackend::Record,
            mention: None,
            instructions: None,
            on_refusal: BTreeMap::new(),
            max_concurrent: default_max_concurrent(),
            stale_after_minutes: default_stale_after_minutes(),
        }
    }
}

pub(super) fn default_routing_schema_version() -> u32 {
    REVIEW_ROUTING_SCHEMA_VERSION
}
