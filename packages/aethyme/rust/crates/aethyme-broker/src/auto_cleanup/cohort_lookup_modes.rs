//! The read and write forms of the cohort lookup.

use super::*;

impl Broker {
    pub(super) fn closed_artifact_checkout_cohort_for_session_mode(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
        purpose: ClosedCohortPurpose,
    ) -> Result<Option<ClosedArtifactCheckoutCohort>, BrokerOpError> {
        Ok(
            match self.closed_artifact_checkout_cohort_for_session_detailed_mode(
                session_id, worktree, deadline, purpose,
            )? {
                ClosedArtifactCheckoutCohortResolution::Available(cohort) => Some(cohort),
                ClosedArtifactCheckoutCohortResolution::Unavailable(_) => None,
            },
        )
    }

    /// Construct one complete cohort and retain the first failed proof as a
    /// typed reason for bounded worker diagnostics. The apply-time snapshot
    /// remains authoritative and detects any change since this lookup.
    pub(crate) fn closed_artifact_checkout_cohort_for_session_detailed(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
    ) -> Result<ClosedArtifactCheckoutCohortResolution, BrokerOpError> {
        self.closed_artifact_checkout_cohort_for_session_detailed_mode(
            session_id,
            worktree,
            deadline,
            ClosedCohortPurpose::Reclaim,
        )
    }
}
