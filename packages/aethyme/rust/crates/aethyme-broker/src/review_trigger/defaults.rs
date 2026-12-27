//! The default schedule and trigger policy.

use super::*;

impl Default for ReviewSchedule {
    fn default() -> Self {
        // Ten minutes absorbs a burst of pushes without deferring a review
        // anyone is waiting on; eight is generous for one pull request while
        // still bounding a runaway branch.
        Self {
            debounce_seconds: 600,
            max_per_pull_request: 8,
            always_on_new_head: false,
            freshness: ReviewFreshness::Head,
        }
    }
}

pub(super) fn default_trigger_schema_version() -> u32 {
    REVIEW_TRIGGER_SCHEMA_VERSION
}

impl Default for ReviewTriggerPolicy {
    fn default() -> Self {
        Self {
            schema_version: REVIEW_TRIGGER_SCHEMA_VERSION,
            enabled: false,
            rule: Vec::new(),
            schedule: BTreeMap::new(),
            default_schedule: ReviewSchedule::default(),
            include_forks: false,
            comment_templates: BTreeMap::new(),
        }
    }
}
