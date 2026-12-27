//! Whether a session's checkout may be cleaned up.

use super::*;

impl Broker {
    pub(in super::super) fn cleanup_eligibility(
        &self,
        session_id: i64,
        worktree_path: &Path,
    ) -> Result<(CleanupDisposition, String, Option<CleanupProvenance>), BrokerOpError> {
        let delivery_targets = self.cleanup_delivery_targets()?;
        let mut landing_cache = crate::representation::LandingVerdictCache::default();
        self.cleanup_eligibility_with_targets_and_cache(
            session_id,
            worktree_path,
            &delivery_targets,
            &mut landing_cache,
        )
    }

    fn cleanup_eligibility_with_targets_and_cache(
        &self,
        session_id: i64,
        worktree_path: &Path,
        delivery_targets: &[String],
        landing_cache: &mut crate::representation::LandingVerdictCache,
    ) -> Result<(CleanupDisposition, String, Option<CleanupProvenance>), BrokerOpError> {
        self.cleanup_eligibility_with_status_limits(
            session_id,
            worktree_path,
            delivery_targets,
            landing_cache,
            CleanupStatusLimits::new(
                self.landing_deadline.get(),
                crate::git::MAX_CLEANUP_STATUS_OUTPUT_BYTES,
                crate::git::MAX_CLEANUP_STATUS_PATH_FIELDS,
            ),
        )
    }

    pub(super) fn cleanup_eligibility_with_status_limits(
        &self,
        session_id: i64,
        worktree_path: &Path,
        delivery_targets: &[String],
        landing_cache: &mut crate::representation::LandingVerdictCache,
        status_limits: CleanupStatusLimits,
    ) -> Result<(CleanupDisposition, String, Option<CleanupProvenance>), BrokerOpError> {
        let session = self.store.session(session_id)?;
        self.cleanup_eligibility_with_provenance(worktree_path, status_limits, |session_head| {
            self.cleanup_provenance_with_cache(
                &session,
                session_head,
                delivery_targets,
                landing_cache,
            )
            .map(|(provenance, reason)| {
                CleanupProvenanceAssessment::Checked(Box::new(provenance), reason)
            })
        })
    }

    /// Run the complete checkout/status preflight before classifying a missing
    /// landing proof. Recovery archives can preserve unproven commits; an
    /// incomplete inventory must never be treated as only unavailable proof.
    pub(super) fn cleanup_eligibility_with_provenance<F>(
        &self,
        worktree_path: &Path,
        status_limits: CleanupStatusLimits,
        inspect_provenance: F,
    ) -> Result<(CleanupDisposition, String, Option<CleanupProvenance>), BrokerOpError>
    where
        F: FnOnce(&str) -> Result<CleanupProvenanceAssessment, BrokerOpError>,
    {
        let _span = crate::phase_telemetry::span("cleanup_eligibility");
        let _inspection_deadline = crate::git::limit_git_until(status_limits.deadline);
        if worktree_path == self.main_root.as_path() {
            return Ok((
                CleanupDisposition::UnsafePath,
                "the primary checkout is never removable by broker cleanup".into(),
                None,
            ));
        }
        let metadata =
            std::fs::symlink_metadata(worktree_path).map_err(|source| BrokerError::Io {
                path: worktree_path.to_path_buf(),
                source,
            })?;
        if metadata.file_type().is_symlink() {
            return Ok((
                CleanupDisposition::UnsafePath,
                "worktree path is a symlink".into(),
                None,
            ));
        }

        let checkout = GitRepo::discover(worktree_path)?;
        let canonical_path = worktree_path
            .canonicalize()
            .map_err(|source| BrokerError::Io {
                path: worktree_path.to_path_buf(),
                source,
            })?;
        if checkout.root() != canonical_path {
            return Ok((
                CleanupDisposition::UnsafePath,
                "worktree path resolves to a parent repository rather than its own checkout".into(),
                None,
            ));
        }
        match checkout.is_dirty_until_with_limits(
            status_limits.deadline,
            status_limits.output_bytes,
            status_limits.path_fields,
        ) {
            Ok(false) => {}
            Ok(true) => {
                return Ok((
                    CleanupDisposition::Dirty,
                    "worktree has uncommitted or untracked changes".into(),
                    None,
                ));
            }
            Err(error) => {
                return Ok((
                    CleanupDisposition::InspectionFailed,
                    self.cleanup_inspection_failure(&error),
                    None,
                ));
            }
        }

        let ignored_verdict = crate::auto_cleanup::AutoCleanupPolicy::load(self.main_root())
            .and_then(|policy| crate::auto_cleanup::ignored_content_reason(worktree_path, &policy));
        match ignored_verdict {
            Ok(None) => {}
            Ok(Some(reason)) | Err(reason) => {
                return Ok((CleanupDisposition::Dirty, reason, None));
            }
        }

        let session_head = checkout.head_commit()?;
        let (provenance, reason) = match inspect_provenance(&session_head) {
            Ok(CleanupProvenanceAssessment::Checked(provenance, reason)) => (*provenance, reason),
            Ok(CleanupProvenanceAssessment::ArchivePreservation { ancestry_proven }) => {
                return Ok(if ancestry_proven {
                    (
                        CleanupDisposition::Eligible,
                        "session HEAD is reachable from a delivery target".into(),
                        None,
                    )
                } else {
                    (
                        CleanupDisposition::UnprovenProvenance,
                        "recovery preserves commits without evaluating exact-content landing proof"
                            .into(),
                        None,
                    )
                });
            }
            Err(BrokerOpError::RepresentationUnavailable { reason }) => {
                return Ok((
                    CleanupDisposition::UnprovenProvenance,
                    format!("landing proof unavailable; preserved the checkout: {reason}"),
                    None,
                ));
            }
            Err(error) => return Err(error),
        };
        let disposition = match provenance.representation {
            CleanupRepresentation::Represented => CleanupDisposition::Eligible,
            CleanupRepresentation::Pending => CleanupDisposition::PendingCommits,
            CleanupRepresentation::Unproven => CleanupDisposition::UnprovenProvenance,
        };
        Ok((disposition, reason, Some(provenance)))
    }
}
