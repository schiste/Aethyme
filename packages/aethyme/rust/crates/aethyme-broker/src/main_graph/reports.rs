//! Build reports and durations.

use super::*;

impl BuildReport {
    pub(super) fn bare(
        outcome: Outcome,
        reason: Option<String>,
        locator: &Locator,
        started: Instant,
    ) -> Self {
        Self {
            outcome,
            reason,
            commit: None,
            incremental: false,
            full_reason: None,
            files: 0,
            parsed_files: 0,
            files_reparsed: 0,
            edges: 0,
            unresolved_local: 0,
            phases_ms: std::collections::BTreeMap::new(),
            elapsed_ms: millis(started.elapsed()),
            generation_bytes: 0,
            graph_root: locator.root.clone(),
        }
    }
}

pub(super) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn ms_i64(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
