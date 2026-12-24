//! Stable names of the reasons a landed close declines.

use super::*;

impl LandedSessionDecline {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::RecentActivity => "recent_activity",
            Self::Changed => "changed",
            Self::ProcessAlive => "process_alive",
            Self::HolderAlive => "holder_alive_current",
            Self::HolderUnbound => "holder_unbound",
            Self::HolderUnknown => "holder_unknown",
            Self::LeaseHeld => "lease_held",
            Self::LeaseUnknown => "lease_unknown",
            Self::WorktreeUnavailable => "worktree_unavailable",
            Self::Busy => "busy",
            Self::OperationActive => "operation_active",
            Self::OperationUnknown => "operation_unknown",
            Self::PolicyUnavailable => "policy_unavailable",
            Self::AutoRemoveDisabled => "auto_remove_disabled",
            Self::Pinned => "pinned",
            Self::PullRequestUnmerged => "pull_request_unmerged",
            Self::NoSessionCommits => "no_session_commits",
            Self::NoLandingEvidence => "no_landing_evidence",
            Self::NotLanded => "not_landed",
            Self::LandingUnknown => "landing_unknown",
            Self::WorktreeUnclean => "worktree_unclean",
            Self::MovedBeforeClose => "moved_before_close",
            Self::UpstreamMoved => "upstream_moved",
            Self::BudgetExhausted => "budget_exhausted",
            Self::ProofTimedOut => "proof_timed_out",
            Self::Adopted => "adopted",
            Self::HolderAliveInUse => "holder_alive_in_use",
        }
    }

    /// The `phase_counts` name one decline adds to the command's metrics.
    pub(crate) const fn telemetry_name(self) -> &'static str {
        match self {
            Self::RecentActivity => "landed_sessions_declined_recent_activity",
            Self::Changed => "landed_sessions_declined_changed",
            Self::ProcessAlive => "landed_sessions_declined_process_alive",
            Self::HolderAlive => "landed_sessions_declined_holder_alive_current",
            Self::HolderUnbound => "landed_sessions_declined_holder_unbound",
            Self::HolderUnknown => "landed_sessions_declined_holder_unknown",
            Self::LeaseHeld => "landed_sessions_declined_lease_held",
            Self::LeaseUnknown => "landed_sessions_declined_lease_unknown",
            Self::WorktreeUnavailable => "landed_sessions_declined_worktree_unavailable",
            Self::Busy => "landed_sessions_declined_busy",
            Self::OperationActive => "landed_sessions_declined_operation_active",
            Self::OperationUnknown => "landed_sessions_declined_operation_unknown",
            Self::PolicyUnavailable => "landed_sessions_declined_policy_unavailable",
            Self::AutoRemoveDisabled => "landed_sessions_declined_auto_remove_disabled",
            Self::Pinned => "landed_sessions_declined_pinned",
            Self::PullRequestUnmerged => "landed_sessions_declined_pull_request_unmerged",
            Self::NoSessionCommits => "landed_sessions_declined_no_session_commits",
            Self::NoLandingEvidence => "landed_sessions_declined_no_landing_evidence",
            Self::NotLanded => "landed_sessions_declined_not_landed",
            Self::LandingUnknown => "landed_sessions_declined_landing_unknown",
            Self::WorktreeUnclean => "landed_sessions_declined_worktree_unclean",
            Self::MovedBeforeClose => "landed_sessions_declined_moved_before_close",
            Self::UpstreamMoved => "landed_sessions_declined_upstream_moved",
            Self::BudgetExhausted => "landed_sessions_declined_budget_exhausted",
            Self::ProofTimedOut => "landed_sessions_declined_proof_timed_out",
            Self::Adopted => "landed_sessions_declined_adopted",
            Self::HolderAliveInUse => "landed_sessions_declined_holder_alive_in_use",
        }
    }

    /// The reason a landed-lane outcome other than `Closed` kept the session.
    pub(crate) fn from_outcome(outcome: AbandonedSessionCloseOutcome) -> Option<Self> {
        Some(match outcome {
            AbandonedSessionCloseOutcome::Closed => return None,
            AbandonedSessionCloseOutcome::LandedDeclined(reason) => reason,
            AbandonedSessionCloseOutcome::NotDue => Self::RecentActivity,
            AbandonedSessionCloseOutcome::Changed => Self::Changed,
            AbandonedSessionCloseOutcome::ActiveProcess => Self::ProcessAlive,
            AbandonedSessionCloseOutcome::HolderUnavailable => Self::HolderUnknown,
            AbandonedSessionCloseOutcome::LeaseHeld => Self::LeaseHeld,
            AbandonedSessionCloseOutcome::LeaseUnavailable => Self::LeaseUnknown,
            AbandonedSessionCloseOutcome::WorktreeActivityUnavailable => Self::WorktreeUnavailable,
            AbandonedSessionCloseOutcome::LifecycleBusy
            | AbandonedSessionCloseOutcome::DatabaseBusy
            | AbandonedSessionCloseOutcome::OperationGuardBusy => Self::Busy,
            AbandonedSessionCloseOutcome::OperationActive => Self::OperationActive,
            AbandonedSessionCloseOutcome::OperationEvidenceUnavailable
            | AbandonedSessionCloseOutcome::LegacyArtifactMarkers(_) => Self::OperationUnknown,
        })
    }
}
