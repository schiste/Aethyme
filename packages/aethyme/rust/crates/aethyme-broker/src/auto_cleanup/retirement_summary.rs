//! The summary of a session-retirement round.

use super::*;

impl AutoCleanupReport {
    /// What `broker status` reports about the landed lane, if it judged any
    /// session in this report.
    pub fn landed_session_retirement_view(&self) -> Option<LandedSessionRetirementView> {
        (self.landed_sessions_examined > 0
            || self.abandonment_sessions_examined > 0
            || !self.sessions_closed_by_reason.is_empty())
        .then(|| LandedSessionRetirementView {
            abandonment_examined: self.abandonment_sessions_examined,
            abandonment: (self.abandonment_sessions_examined > 0).then(|| {
                AbandonmentRetirementView {
                    examined: self.abandonment_sessions_examined,
                    closed: self.abandonment_sessions_closed,
                    kept: self.abandonment_sessions_kept.clone(),
                }
            }),
            cursor_start: self.retirement_cursor_start,
            closed_by_holder_evidence: self.sessions_closed_by_holder_evidence.clone(),
            evaluated_at_ms: self
                .retirement_evaluated_at_ms
                .unwrap_or(self.evaluated_at_ms),
            closed_by_reason: self.sessions_closed_by_reason.clone(),
            examined: self.landed_sessions_examined,
            closed: self.landed_sessions_closed,
            merged_pull_request_examined: self.merged_pull_request_sessions_examined,
            merged_pull_request_closed: self.merged_pull_request_sessions_closed,
            declined: self.landed_sessions_declined.clone(),
            cursor: self.retirement_cursor,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionRetirementDeferredReason {
    /// The abandonment window could not be established from repository policy.
    RetentionPolicyUnavailable { message: String },
    /// The bounded maintenance deadline elapsed before the next session was checked.
    DeadlineExceeded { after_session_id: i64 },
    /// The recorded task holder could not be observed completely.
    HolderLivenessUnavailable { session_id: i64 },
    /// The existing worktree's Git activity metadata was not readable.
    WorktreeActivityUnavailable { session_id: i64 },
    /// Another lifecycle operation held the nonblocking close claim.
    LifecycleBusy { session_id: i64 },
    /// An admitted session command still holds the task operation guard.
    OperationGuardBusy { session_id: i64 },
    /// A gate, artifact producer, or other process is still using this task.
    OperationActive { session_id: i64 },
    /// Task operation or process-use evidence could not be established.
    OperationEvidenceUnavailable { session_id: i64 },
    /// Artifact-use markers saved before a device renumber keep the checkout
    /// (rule `legacy_marker_device_renumber`); `markers` counts them.
    LegacyArtifactMarkers { session_id: i64, markers: usize },
    /// A concurrent SQLite writer prevented the atomic abandonment transition.
    DatabaseBusy { session_id: i64 },
    /// A concurrent SQLite writer prevented retirement cursor progress.
    CursorBusy,
    /// Lease liveness evidence was unavailable or an active lease still held.
    LeaseLivenessUnavailable { session_id: i64 },
    /// More open sessions remain in the current fixed-high-water lap.
    MoreSessionsRemain {
        after_session_id: i64,
        high_water_session_id: i64,
    },
}

#[derive(Debug, Default)]
pub(super) struct SessionRetirementSummary {
    pub(super) retired: usize,
    pub(super) deferred: usize,
    pub(super) reasons: Vec<SessionRetirementDeferredReason>,
    pub(super) landed_examined: usize,
    pub(super) landed_closed: usize,
    pub(super) landed_declined: std::collections::BTreeMap<&'static str, usize>,
    pub(super) landed_elapsed_ms: u64,
    /// Of `landed_examined`/`landed_closed`, the sessions judged in the
    /// merged-pull-request window (`session_merged_after_hours`).
    pub(super) merged_examined: usize,
    pub(super) merged_closed: usize,
    /// Sessions closed, per lane reason: `merged_pull_request_landed`,
    /// `landed`, `abandoned`.
    pub(super) closed_by_reason: std::collections::BTreeMap<&'static str, usize>,
    /// Sessions the oldest-first lap asked the abandonment window first.
    pub(super) abandonment_examined: usize,
    /// Of those, the sessions it closed, and the ones it kept per
    /// `AbandonmentKeepReason` code.
    pub(super) abandonment_closed: usize,
    pub(super) abandonment_kept: std::collections::BTreeMap<&'static str, usize>,
    /// The cursor as this pass read it, before any lap restart.
    pub(super) cursor_start: Option<SessionRetirementCursorPosition>,
    /// Sessions closed, per holder evidence: `gone`, `moved_on`,
    /// `lease_expired`, `unbound`.
    pub(super) closed_by_holder_evidence: std::collections::BTreeMap<&'static str, usize>,
    pub(super) cursor: Option<SessionRetirementCursorPosition>,
    /// Some session was passed over: no time or budget left, no process
    /// table, or a likely-landed queue longer than one pass takes.
    pub(super) cut_short: bool,
}

impl SessionRetirementSummary {
    /// Whether this pass ended a round over the open sessions and judged
    /// each of them. A session put off by its own evidence (a running
    /// command, a busy lock) was judged; one the pass had no time for was not.
    pub(super) fn ended_whole_round(&self) -> bool {
        !self.cut_short
            && self.cursor.is_some_and(|cursor| {
                cursor.high_water_session_id > 0
                    && cursor.after_session_id >= cursor.high_water_session_id
            })
            && !self.reasons.iter().any(|reason| {
                matches!(
                    reason,
                    SessionRetirementDeferredReason::DeadlineExceeded { .. }
                        | SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                        | SessionRetirementDeferredReason::CursorBusy
                        | SessionRetirementDeferredReason::DatabaseBusy { .. }
                )
            })
    }
}

impl Broker {
    /// The holder evidence the close of `session_id` recorded in its latest
    /// `session.abandoned` event.
    pub(super) fn closed_holder_evidence(&self, session_id: i64) -> &'static str {
        let evidence = self
            .store_ref()
            .latest_session_abandoned_event(session_id)
            .ok()
            .flatten()
            .and_then(|event| event.payload_json)
            .and_then(|payload| serde_json::from_str::<serde_json::Value>(&payload).ok())
            .and_then(|payload| payload["holder_evidence"].as_str().map(str::to_string));
        match evidence.as_deref() {
            Some("gone") => "gone",
            Some("moved_on") => "moved_on",
            Some("lease_expired") => "lease_expired",
            Some("unbound") => "unbound",
            _ => "unknown",
        }
    }
}
