//! What a landed-close decline permits next.

use super::*;

impl LandedSessionDecline {
    /// Whether the landed proof itself reached this answer, so a
    /// `proof_timed_out` streak ends: the landing proof concluded (not
    /// landed, no evidence or commits to search for) or the cleanliness
    /// listing finished (unclean, or work since the proof). A cheap decline
    /// decided before the proof ran (recent activity, a live process, a held
    /// lease, a changed row, a moved default branch), contention, running out
    /// of time and unreadable evidence leave the streak as it was.
    pub(crate) const fn is_conclusive(self) -> bool {
        matches!(
            self,
            Self::NotLanded
                | Self::NoLandingEvidence
                | Self::NoSessionCommits
                | Self::WorktreeUnclean
                | Self::MovedBeforeClose
        )
    }

    /// Whether the abandonment lane may still judge the session by its own
    /// rules after this decline. Contention and unknown or active process
    /// evidence apply to both lanes alike, so they are reported once instead
    /// of being asked twice. A missing checkout is not among them: the
    /// abandonment lane closes such a session without reading it.
    pub(crate) const fn allows_abandonment_fallback(self) -> bool {
        !matches!(
            self,
            Self::Busy
                | Self::HolderUnknown
                | Self::LeaseHeld
                | Self::LeaseUnknown
                | Self::OperationActive
                | Self::OperationUnknown
                | Self::MovedBeforeClose
                | Self::BudgetExhausted
                | Self::ProofTimedOut
        )
    }
}

/// Record why the close path keeps the session and return `outcome`. The
/// reason rides on the pass's process table (one per pass) so the caller can
/// count it without every outcome variant carrying a payload.
pub(super) fn keep_with(
    process_table: &crate::session_holder::RecordedHolderProcessTable,
    reason: AbandonmentKeepReason,
    outcome: AbandonedSessionCloseOutcome,
) -> AbandonedSessionCloseOutcome {
    process_table.note_keep_reason(reason);
    outcome
}
