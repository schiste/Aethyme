//! The cohort as removal reads it.

use super::*;

impl Broker {
    /// [`Self::closed_artifact_checkout_cohort_for_session_detailed`] for
    /// automatic whole-checkout removal. It accepts the same ownership
    /// re-proof as GC reclaim; only its telemetry lane differs
    /// ([`ClosedCohortPurpose::CheckoutRemoval`]).
    pub(super) fn closed_checkout_cohort_for_removal(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
    ) -> Result<ClosedArtifactCheckoutCohortResolution, BrokerOpError> {
        self.closed_artifact_checkout_cohort_for_session_detailed_mode(
            session_id,
            worktree,
            deadline,
            ClosedCohortPurpose::CheckoutRemoval,
        )
    }

    /// Exclude a removed spawn's historical alias only after proving that its
    /// cleanup preceded the current checkout instance, described by any one of
    /// `current_witnesses`. Returns the proven predecessor's snapshot.
    pub(super) fn removed_historical_checkout_alias(
        &self,
        alias_id: i64,
        owner: &Session,
        current_witnesses: &[&crate::events::SpawnedWorktreeInstanceWitness],
    ) -> Result<Option<ClosedArtifactSessionSnapshot>, BrokerOpError> {
        let alias = self.store_ref().session(alias_id)?;
        if alias.origin != SessionOrigin::Spawned
            || alias.status != crate::types::SessionStatus::Cleaned
            || alias.cleanup_state != SessionCleanupState::Cleaned
        {
            return Ok(None);
        }
        let Some(old_witness) = self
            .store_ref()
            .spawned_worktree_instance_witness(alias_id)?
        else {
            return Ok(None);
        };
        let handoff = match self.latest_handoff_for_session(alias_id) {
            Ok(handoff) => handoff,
            Err(BrokerOpError::HandoffNotFoundForSession { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let proven = current_witnesses.iter().any(|current| {
            proves_removed_historical_instance(&alias, owner, &old_witness, current, &handoff)
        });
        Ok(proven.then(|| ClosedArtifactSessionSnapshot {
            id: alias.id,
            worktree_path: alias.worktree_path.clone(),
            branch: alias.branch.clone(),
            origin: alias.origin,
            spawned_instance_witness: Some(old_witness),
        }))
    }

    /// Snapshot one retained checkout's full canonical cohort and its
    /// spawn-time owner. Adopted rows participate in the cohort identity but
    /// cannot supply automatic cleanup authority.
    pub(crate) fn closed_artifact_checkout_cohort_snapshot(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
    ) -> Result<Option<ClosedArtifactCheckoutCohort>, BrokerOpError> {
        let Some(cohort) =
            self.closed_artifact_checkout_cohort_for_session(session_id, worktree, deadline)?
        else {
            return Ok(None);
        };
        if cohort.owner_session_id() != session_id {
            return Ok(None);
        }
        Ok(Some(cohort))
    }
}
