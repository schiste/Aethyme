//! The cleanup removal entry points, with and without an archive.

use super::*;

impl Broker {
    /// Remove a worktree only after an archive was written and verified.
    /// The exact reviewed plan, including protected ignored files and policy,
    /// is recomputed under the lifecycle claim immediately before removal.
    pub(crate) fn cleanup_after_recovery_archive(
        &mut self,
        session_id: i64,
        archived_plan: &crate::CleanupResolvePlan,
        archive_path: &Path,
    ) -> Result<(), BrokerOpError> {
        let initial_session = self.store.session(session_id)?;
        let _lifecycle_claim = self.claim_worktree_lifecycle()?;
        let session = self.store.session(session_id)?;
        ensure_lifecycle_session_unchanged(session_id, &initial_session, &session)?;
        self.cleanup_under_lifecycle_claim(
            &session,
            true,
            Some(CleanupArchiveGuard::LegacySpawned {
                plan: archived_plan,
                archive_path,
            }),
        )
    }

    /// Remove an explicitly reviewed retirement target only after its archive
    /// was written and verified. The opt-in is per call and must agree with
    /// the plan's captured origin; adopted session branches are retained.
    pub(crate) fn cleanup_after_recovery_archive_for_retirement(
        &mut self,
        session_id: i64,
        archived_plan: &crate::CleanupResolvePlan,
        archive_path: &Path,
        allow_adopted: bool,
        expected_cohort: Option<&crate::auto_cleanup::ClosedArtifactCheckoutCohort>,
    ) -> Result<(), BrokerOpError> {
        let initial_session = self.store.session(session_id)?;
        let _lifecycle_claim = self.claim_worktree_lifecycle()?;
        let session = self.store.session(session_id)?;
        ensure_lifecycle_session_unchanged(session_id, &initial_session, &session)?;
        if archived_plan.session_id != session_id
            || archived_plan.target_origin != session.origin
            || (session.origin == SessionOrigin::Adopted && !allow_adopted)
            || expected_cohort.is_some_and(|cohort| cohort.owner_session_id() != session_id)
        {
            return Err(BrokerOpError::CleanupResolveRefused {
                id: session_id,
                reason: "retirement archive does not match the exact closed session and explicit origin opt-in".into(),
            });
        }
        self.cleanup_under_lifecycle_claim(
            &session,
            true,
            Some(CleanupArchiveGuard::Retirement {
                plan: archived_plan,
                archive_path,
                allow_adopted,
                expected_cohort,
            }),
        )
    }

    /// Perform cleanup while the caller holds the repository lifecycle claim.
    /// Finish uses this after recording its durable cleanup intent under the
    /// same claim; reacquiring here would deadlock on the persistent lock.
    pub(in super::super) fn cleanup_without_archive_under_lifecycle_claim(
        &mut self,
        session: &Session,
        force: bool,
    ) -> Result<(), BrokerOpError> {
        self.cleanup_under_lifecycle_claim(session, force, None)
    }

    pub(super) fn cleanup_under_lifecycle_claim(
        &mut self,
        session: &Session,
        force: bool,
        archive_guard: Option<CleanupArchiveGuard<'_>>,
    ) -> Result<(), BrokerOpError> {
        let status_limits = CleanupStatusLimits::for_removal(
            self.landing_deadline.get(),
            crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
            crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            archive_guard.is_some(),
        );
        // No cleanup path consumes archive intents yet. Even an otherwise
        // verified archive guard must retain the checkout until a matching,
        // fully validated resume path is wired.
        self.refuse_pending_archive_cleanup_intent(session, status_limits.deadline)?;
        self.cleanup_under_lifecycle_claim_with_status_limits(
            session,
            force,
            archive_guard,
            status_limits,
        )
    }
}
