//! Whether a head landed on a delivery target or is preserved.

use super::*;

impl Broker {
    /// The first delivery target `head`'s work landed on, with its evidence.
    ///
    /// Ancestry is asked of every target before any target gets the deep
    /// content and patch search (#588). The targets arrive sorted by SHA, so
    /// asking each one the full question in turn made a merged branch pay a
    /// candidate walk over whichever non-containing target sorted first --
    /// a trailing primary checkout, or an integration branch that diverged --
    /// before reaching the one a single `merge-base --is-ancestor` settles.
    /// Only squash and rebase deliveries, which ancestry cannot see, reach the
    /// search.
    pub(in super::super) fn landing_on_delivery_targets(
        &self,
        head: &str,
        delivery_targets: &[String],
    ) -> Result<Option<(String, crate::LandingEvidence, Option<String>)>, BrokerOpError> {
        // The broker's own cache: a pass that judges the same sessions lap
        // after lap (gc's landed lane) asked this question again for every
        // lap and ran the whole content search each time. Keys are exact
        // commit ids, so a moved head or tip is a different key and searches
        // in full; only complete verdicts are kept. A re-entrant call (never
        // expected) falls back to a throwaway cache. A hit is equivalent to
        // a fresh search: it reads immutable objects, keys hold full ids, and
        // the merge base is recomputed live. The cache is size-capped.
        match self.landing_verdicts.try_borrow_mut() {
            Ok(mut shared) => {
                self.landing_on_delivery_targets_with_cache(head, delivery_targets, &mut shared)
            }
            Err(_) => self.landing_on_delivery_targets_with_cache(
                head,
                delivery_targets,
                &mut crate::representation::LandingVerdictCache::default(),
            ),
        }
    }

    pub(super) fn landing_on_delivery_targets_with_cache(
        &self,
        head: &str,
        delivery_targets: &[String],
        landing_cache: &mut crate::representation::LandingVerdictCache,
    ) -> Result<Option<(String, crate::LandingEvidence, Option<String>)>, BrokerOpError> {
        if let Some(target) = delivery_targets
            .iter()
            .find(|target| self.repo.is_ancestor(head, target))
        {
            return Ok(Some((
                target.clone(),
                crate::LandingEvidence::Ancestry,
                None,
            )));
        }
        for target in delivery_targets {
            if let crate::LandingVerdict::Landed {
                evidence,
                landed_by,
            } = crate::representation::work_landed_with_cache(
                &self.repo,
                head,
                target,
                self.landing_deadline.get(),
                crate::representation::LandingSearchProfile::default(),
                landing_cache,
            )? {
                return Ok(Some((target.clone(), evidence, landed_by)));
            }
        }
        Ok(None)
    }

    /// Eligibility judged from the session branch rather than the worktree.
    pub(super) fn branch_provenance_disposition(
        &self,
        session: &Session,
        session_head: &str,
        delivery_targets: CleanupDeliveryTargets<'_>,
        landing_cache: &mut crate::representation::LandingVerdictCache,
    ) -> Result<(CleanupDisposition, String, Option<CleanupProvenance>), BrokerOpError> {
        let owned_delivery_targets;
        let delivery_targets = match delivery_targets {
            CleanupDeliveryTargets::ArchivePreservation { .. } => {
                return Ok((
                    CleanupDisposition::UnprovenProvenance,
                    "recovery requires a complete readable checkout inventory".into(),
                    None,
                ));
            }
            CleanupDeliveryTargets::Snapshot(targets) => targets,
            CleanupDeliveryTargets::Fresh => {
                owned_delivery_targets = self.cleanup_delivery_targets()?;
                &owned_delivery_targets
            }
            CleanupDeliveryTargets::SnapshotUnavailable => {
                return Ok((
                    CleanupDisposition::InspectionFailed,
                    CLEANUP_TARGET_SNAPSHOT_UNAVAILABLE.into(),
                    None,
                ));
            }
        };
        Ok(
            match self.cleanup_provenance_with_cache(
                session,
                session_head,
                delivery_targets,
                landing_cache,
            ) {
                Ok((provenance, reason)) => {
                    let disposition = match provenance.representation {
                        CleanupRepresentation::Represented => CleanupDisposition::Eligible,
                        CleanupRepresentation::Pending => CleanupDisposition::PendingCommits,
                        CleanupRepresentation::Unproven => CleanupDisposition::UnprovenProvenance,
                    };
                    (disposition, reason, Some(provenance))
                }
                Err(error) => (
                    CleanupDisposition::InspectionFailed,
                    self.cleanup_inspection_failure(&error),
                    None,
                ),
            },
        )
    }

    pub(super) fn archive_preservation_ancestry(
        &self,
        head: &str,
        delivery_targets: &[String],
        ancestry_memo: Option<&crate::cleanup_resolve::PlanAncestryMemo>,
        deadline: std::time::Instant,
    ) -> Result<CleanupProvenanceAssessment, BrokerOpError> {
        let _deadline = crate::git::limit_git_until(deadline);
        let mut unavailable = None;
        for target in delivery_targets {
            let checked = match ancestry_memo {
                Some(memo) => memo.check_until(self.repo_handle(), head, target, Some(deadline)),
                None => self
                    .repo_handle()
                    .is_ancestor_checked(head, target)
                    .map_err(|error| error.to_string()),
            };
            match checked {
                Ok(true) => {
                    return Ok(CleanupProvenanceAssessment::ArchivePreservation {
                        ancestry_proven: true,
                    });
                }
                Ok(false) => {}
                Err(error) => unavailable = Some(error.to_string()),
            }
        }
        if let Some(reason) = unavailable {
            // The caller classifies unavailable proof as unproven only after
            // complete checkout inspection. No negative landing claim is made.
            return Err(BrokerOpError::RepresentationUnavailable { reason });
        }
        Ok(CleanupProvenanceAssessment::ArchivePreservation {
            ancestry_proven: false,
        })
    }
}
