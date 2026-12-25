//! Applying a plan and compacting a closed checkout.

use super::*;

impl Broker {
    /// Apply a reviewed resolve plan: write the archive, verify it by reading
    /// it back, and only then remove the worktree through ordinary cleanup.
    pub fn cleanup_resolve_apply(
        &mut self,
        session_id: i64,
        confirm: &str,
    ) -> Result<CleanupResolveOutcome, BrokerOpError> {
        self.cleanup_resolve_apply_with_post_archive_hook(session_id, confirm, || {})
    }

    /// Apply an explicitly reviewed compact-retirement plan. This uses archive
    /// schema 6, which carries an immutable retention floor and pins the exact
    /// incremental-bundle prerequisites in the repository before removal.
    pub fn cleanup_resolve_retirement_apply(
        &mut self,
        session_id: i64,
        confirm: &str,
        allow_adopted: bool,
    ) -> Result<CleanupResolveOutcome, BrokerOpError> {
        self.cleanup_resolve_apply_with_bundle_writer_mode(
            session_id,
            confirm,
            || {},
            sync_archive_directory,
            |main_root, archive_root| {
                crate::disk_headroom::available_headroom_at_or_above_for(main_root, archive_root)
            },
            true,
            allow_adopted,
            None,
            None,
            None,
            RecoveryBundleWriter {
                max_bytes: MAX_RECOVERY_BUNDLE_BYTES,
                write_to: write_recovery_bundle_to_file,
            },
        )
    }

    /// Compact a complete, safely owned closed checkout under the opt-in
    /// automatic policy. The cohort is checked before writing and again under
    /// the final lifecycle claim; the persisted owner witness is part of the
    /// deterministic retirement digest.
    pub(crate) fn compact_closed_checkout(
        &mut self,
        expected_cohort: &crate::auto_cleanup::ClosedArtifactCheckoutCohort,
        deadline: Instant,
    ) -> Result<Option<CleanupResolveOutcome>, BrokerOpError> {
        let policy = crate::load_retention_policy(self.main_root())?;
        if !policy.compact_closed_worktrees || Instant::now() >= deadline {
            return Ok(None);
        }
        let session_id = expected_cohort.owner_session_id();
        // The retirement lane's checkouts are never compacted by this lane.
        if self.checkout_retirement_owns(session_id) {
            return Ok(None);
        }
        let worktree = expected_cohort.worktree();
        let started = Instant::now();
        if deadline.saturating_duration_since(started)
            < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET
        {
            return Ok(None);
        }
        let attempt_deadline = deadline.min(
            started
                .checked_add(crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET)
                .unwrap_or(deadline),
        );
        let current = self.closed_artifact_checkout_cohort_for_retirement(
            session_id,
            worktree,
            Some(attempt_deadline),
        )?;
        if current.as_ref() != Some(expected_cohort) {
            return Ok(None);
        }
        let Some(witness) = expected_cohort.owner_witness() else {
            return Ok(None);
        };
        let witness_bytes =
            serde_json::to_vec(witness).map_err(|error| BrokerOpError::CleanupResolveRefused {
                id: session_id,
                reason: format!("cannot encode checkout owner witness: {error}"),
            })?;
        let witness_sha256 = sha256_hex(&witness_bytes);
        let _git_deadline = crate::git::limit_git_until(attempt_deadline);
        let context = self.cleanup_resolve_retirement_context_until(Some(attempt_deadline))?;
        let plan = self.cleanup_resolve_retirement_plan_with_witness_and_context(
            session_id,
            &witness_sha256,
            &context,
        )?;
        if attempt_deadline.saturating_duration_since(Instant::now())
            < AUTO_COMPACTION_STAGING_RESERVE
        {
            return Ok(None);
        }
        if plan.target_origin != SessionOrigin::Spawned
            || Path::new(&plan.worktree_path) != worktree
            || plan.retirement_witness_sha256.as_deref() != Some(witness_sha256.as_str())
        {
            return Ok(None);
        }
        let outcome = self.cleanup_resolve_apply_with_bundle_writer_mode(
            session_id,
            &plan.digest,
            || {},
            sync_archive_directory,
            |main_root, archive_root| {
                crate::disk_headroom::available_headroom_at_or_above_for(main_root, archive_root)
            },
            true,
            false,
            Some(&witness_sha256),
            Some(expected_cohort),
            Some(attempt_deadline),
            RecoveryBundleWriter {
                max_bytes: MAX_RECOVERY_BUNDLE_BYTES,
                write_to: write_recovery_bundle_to_file,
            },
        )?;
        Ok(Some(outcome))
    }
}
