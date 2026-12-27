//! Removing leaked artifact-use markers of closed checkouts.

use super::*;

impl Broker {
    /// Remove the leaked artifact-use markers of one closed checkout that the
    /// explicit reconcile proof clears (`gc artifact-use reconcile`), reusing
    /// its plan and apply unchanged: closed cohort, registry witness, running
    /// marker with a recorded identity whose PID/start token and process group
    /// are gone, and the held-lock refusal. Pre-dispatch markers, markers
    /// without an identity and live producers stay. Only marker files are
    /// removed, under the caller's lifecycle claim; the checkout is not
    /// touched. Returns whether any marker was removed.
    pub(super) fn auto_reconcile_artifact_use_markers(
        &mut self,
        candidate: &AutoCleanupCandidate,
        deadline: Option<Instant>,
    ) -> bool {
        use crate::file_lock::artifact_use::{
            ArtifactUseReconcileDisposition as Disposition,
            ArtifactUseReconcileOutcomeKind as Outcome,
        };
        let _span = crate::phase_telemetry::span("artifact_use_auto_reconcile");
        let count = |name: &'static str| crate::phase_telemetry::add(name, Duration::ZERO);
        let session_id = candidate.spawned_owner.id;
        let cohort = match self.closed_artifact_checkout_cohort_for_session_readonly(
            session_id,
            &candidate.worktree,
            deadline,
        ) {
            Ok(ClosedArtifactCheckoutCohortResolution::Available(cohort)) => cohort,
            _ => {
                count("artifact_use_auto_reconcile_kept_unproven");
                return false;
            }
        };
        let primary_root = self.main_root().to_path_buf();
        let registry = (|| {
            let repository = crate::GitRepo::discover(&primary_root).ok()?;
            let git_common_dir = repository.git_common_dir().ok()?;
            let repository_key =
                crate::host_state::repository_key(&primary_root, Some(&git_common_dir));
            let host_database = self.host_operation_database_path().ok()?;
            crate::worktree_registry::artifact_use_primary_root_witness_guard(
                &host_database,
                &primary_root,
                &repository_key,
            )
            .ok()
        })();
        let Some(registry) = registry else {
            count("artifact_use_auto_reconcile_kept_unproven");
            return false;
        };
        let failed = |error: &std::io::Error| {
            // A held lock or busy layout is a live user, not a failure.
            count(if error.kind() == std::io::ErrorKind::WouldBlock {
                "artifact_use_auto_reconcile_kept_live"
            } else {
                "artifact_use_auto_reconcile_failed"
            });
        };
        let plan = match crate::file_lock::artifact_use::plan_artifact_use_marker_reconciliation(
            &primary_root,
            &candidate.worktree,
            session_id,
            &cohort,
            &registry,
        ) {
            Ok(plan) => plan,
            Err(error) => {
                failed(&error);
                return false;
            }
        };
        let mut removable = 0_usize;
        for marker in &plan.markers {
            match &marker.disposition {
                Disposition::RemoveIfConfirmed => removable += 1,
                Disposition::Retain { .. } => count("artifact_use_auto_reconcile_kept_live"),
                Disposition::Unknown { .. } => count("artifact_use_auto_reconcile_kept_unproven"),
            }
        }
        if removable == 0 {
            return false;
        }
        match crate::file_lock::artifact_use::apply_artifact_use_marker_reconciliation(
            &primary_root,
            &candidate.worktree,
            session_id,
            &cohort,
            &registry,
            &plan.digest,
        ) {
            Ok(report) => {
                let mut removed = false;
                for outcome in &report.outcomes {
                    if matches!(outcome.outcome, Outcome::Removed { .. }) {
                        removed = true;
                        count("artifact_use_auto_reconcile_removed");
                    }
                }
                if report.stopped.is_some() {
                    count("artifact_use_auto_reconcile_failed");
                }
                removed
            }
            Err(error) => {
                failed(&error);
                false
            }
        }
    }
}
