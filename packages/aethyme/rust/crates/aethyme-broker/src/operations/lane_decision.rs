//! The narrow lane decision.

use super::*;

/// Which narrow lane a Git write asked for, and why it did not get it.
///
/// Journaled in `coordination_timing` (`narrow_lane`, `narrow_lane_kind`,
/// `narrow_lane_unavailable_reason`) and counted as a phase
/// (`<kind>_narrow_lane_taken` / `<kind>_narrow_lane_unavailable`), so a lane
/// that is never taken says why instead of collapsing into "wide".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NarrowLaneDecision {
    /// `push`, `commit` or `fetch`.
    pub(super) kind: &'static str,
    /// `None` when the lane was taken; otherwise a stable reason code.
    pub(super) unavailable: Option<&'static str>,
}

impl NarrowLaneDecision {
    pub(super) fn phase(&self) -> &'static str {
        match (self.kind, self.unavailable.is_none()) {
            ("push", true) => "push_narrow_lane_taken",
            ("push", false) => "push_narrow_lane_unavailable",
            ("commit", true) => "commit_narrow_lane_taken",
            ("commit", false) => "commit_narrow_lane_unavailable",
            (_, true) => "fetch_narrow_lane_taken",
            (_, false) => "fetch_narrow_lane_unavailable",
        }
    }

    pub(super) fn record(&self, timing: &mut serde_json::Map<String, serde_json::Value>) {
        timing.insert("narrow_lane_kind".into(), json!(self.kind));
        timing.insert(
            "narrow_lane".into(),
            json!(if self.unavailable.is_none() {
                "taken"
            } else {
                "unavailable"
            }),
        );
        timing.insert(
            "narrow_lane_unavailable_reason".into(),
            json!(self.unavailable),
        );
    }
}

/// The lane decision and every lock wait of one coordinated write. Each lock
/// a writer passes is measured separately; `queue_wait_ms` is their total.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LaneTelemetry {
    pub(super) narrow_lane: Option<NarrowLaneDecision>,
    pub(super) wide_intent_wait_ms: Option<i64>,
    pub(super) git_common_lane_wait_ms: Option<i64>,
    pub(super) local_ref_lane_wait_ms: Option<i64>,
    pub(super) repository_lane_wait_ms: Option<i64>,
}
