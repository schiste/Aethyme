//! Deciding whether a session has a removable closed cohort.

use super::*;

impl Broker {
    pub(super) fn closed_artifact_checkout_cohort_for_session_detailed_mode(
        &mut self,
        session_id: i64,
        worktree: &Path,
        deadline: Option<Instant>,
        purpose: ClosedCohortPurpose,
    ) -> Result<ClosedArtifactCheckoutCohortResolution, BrokerOpError> {
        use super::ClosedArtifactCheckoutCohortResolution::{Available, Unavailable};
        use super::ClosedArtifactCheckoutCohortUnavailableReason as Reason;

        let unavailable = Unavailable;
        let Some(mut index_state) = self
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?
        else {
            return Ok(unavailable(Reason::IndexMissing));
        };
        // Successful removals and concurrent authority changes enqueue only
        // their affected rows. Drain those deltas in place; do not restart the
        // full filesystem lap between candidates in one pass.
        while purpose.reclaims()
            && !index_state.complete
            && index_state.after_session_id >= index_state.high_water_session_id
            && index_state.pending_dirty_rows > 0
        {
            if deadline_expired(deadline) {
                return Ok(unavailable(Reason::DeadlineExceeded));
            }
            let Some(next) = self.advance_cleanup_cohort_scan(deadline)? else {
                return Ok(unavailable(if deadline_expired(deadline) {
                    Reason::DeadlineExceeded
                } else {
                    Reason::IndexIncomplete
                }));
            };
            index_state = next;
        }
        if deadline_expired(deadline) {
            return Ok(unavailable(Reason::DeadlineExceeded));
        }
        // Reclaim needs the whole index. Marker review only needs the rows for
        // this checkout, so a busy repository's unrelated session churn is
        // checked below against the pending delta instead of refusing here.
        let scoped_index_check = !index_state.complete || index_state.unresolved_rows != 0;
        if scoped_index_check && purpose.reclaims() {
            return Ok(unavailable(Reason::IndexIncomplete));
        }
        let witness_revision = self.store().cleanup_witness_revision()?;
        let selected = self.store().session(session_id)?;
        if !selected.status.is_closed() || selected.cleanup_state != SessionCleanupState::Closed {
            return Ok(unavailable(Reason::SessionChanged));
        }
        let resolved = ResolvedWorktreePath::resolve(worktree);
        if !resolved.resolution_errors.is_empty() {
            return Ok(unavailable(Reason::PathResolutionFailed));
        }
        if deadline_expired(deadline) {
            return Ok(unavailable(Reason::DeadlineExceeded));
        }
        let Some(canonical_path) = resolved.canonical_or_raw.to_str().map(str::to_owned) else {
            return Ok(unavailable(Reason::PathNotUtf8));
        };
        let checkout_git_dir = resolved.git_dir.clone();
        if scoped_index_check
            && !self.pending_cleanup_delta_spares_checkout(
                &canonical_path,
                checkout_git_dir.as_deref(),
                deadline,
            )?
        {
            return Ok(unavailable(Reason::IndexIncomplete));
        }
        let (sessions, group_truncated) = self.store().cleanup_cohort_sessions_for_path(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            &canonical_path,
        )?;
        if group_truncated {
            return Ok(unavailable(Reason::CohortTruncated));
        }
        if sessions.is_empty() || !sessions.iter().any(|session| session.id == session_id) {
            return Ok(unavailable(Reason::CohortMembershipChanged));
        }
        if sessions.iter().any(|session| {
            !session.status.is_closed() || session.cleanup_state != SessionCleanupState::Closed
        }) {
            return Ok(unavailable(Reason::NonClosedAlias));
        }
        let group_ids = sessions
            .iter()
            .map(|session| session.id)
            .collect::<std::collections::BTreeSet<_>>();

        let mut candidate_paths = std::collections::BTreeSet::new();
        let mut candidate_ancestors = std::collections::BTreeSet::new();
        for path in [&resolved.raw, &resolved.canonical_or_raw] {
            let Some(text) = path.to_str() else {
                return Ok(unavailable(Reason::PathNotUtf8));
            };
            candidate_paths.insert(text.to_owned());
            for ancestor in path.ancestors() {
                let Some(text) = ancestor.to_str() else {
                    return Ok(unavailable(Reason::PathNotUtf8));
                };
                candidate_ancestors.insert(text.to_owned());
            }
        }
        let candidate_paths = candidate_paths.into_iter().collect::<Vec<_>>();
        let candidate_ancestors = candidate_ancestors.into_iter().collect::<Vec<_>>();
        let git_dir = resolved.git_dir.as_deref().and_then(Path::to_str);
        let alias_rows = self.store().cleanup_cohort_alias_rows(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            &candidate_ancestors,
            &candidate_paths,
            git_dir,
        )?;
        let resolved_candidate = resolved;

        let current_witness = if sessions
            .iter()
            .any(|session| session.origin == SessionOrigin::Spawned)
        {
            if deadline_expired(deadline) {
                return Ok(unavailable(Reason::DeadlineExceeded));
            }
            let checkout_result = {
                let _git_deadline = deadline.map(crate::git::limit_git_until);
                GitRepo::discover(&resolved_candidate.canonical_or_raw)
            };
            let checkout = match checkout_result {
                Ok(checkout) => checkout,
                Err(_) => {
                    let reason = if deadline_expired(deadline) {
                        Reason::DeadlineExceeded
                    } else if matches!(
                        std::fs::symlink_metadata(&resolved_candidate.canonical_or_raw),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound
                    ) {
                        Reason::CheckoutMissing
                    } else {
                        Reason::GitCheckoutUnavailable
                    };
                    return Ok(unavailable(reason));
                }
            };
            if deadline_expired(deadline) {
                return Ok(unavailable(Reason::DeadlineExceeded));
            }
            let witness = {
                let _git_deadline = deadline.map(crate::git::limit_git_until);
                checkout.spawned_worktree_instance_witness()
            };
            if deadline_expired(deadline) {
                return Ok(unavailable(Reason::DeadlineExceeded));
            }
            witness
        } else {
            None
        };

        let mut snapshots = Vec::with_capacity(sessions.len());
        let mut owner_session_id = None;
        let mut ownership_reproof = None;
        for session in &sessions {
            if deadline_expired(deadline) {
                return Ok(unavailable(Reason::DeadlineExceeded));
            }
            let spawned_instance_witness = if session.origin == SessionOrigin::Spawned {
                self.store().spawned_worktree_instance_witness(session.id)?
            } else {
                None
            };
            if session.origin == SessionOrigin::Spawned {
                let saved = spawned_instance_witness
                    .as_ref()
                    .filter(|witness| witness.worktree_path == canonical_path);
                let exact = saved.is_some_and(|witness| {
                    current_witness
                        .as_ref()
                        .is_some_and(|current| match purpose {
                            ClosedCohortPurpose::Reclaim
                            | ClosedCohortPurpose::Retirement
                            | ClosedCohortPurpose::CheckoutRemoval => {
                                witness.matches_current_instance(current)
                            }
                            ClosedCohortPurpose::MarkerReview => {
                                witness.matches_instance_for_marker_review(current)
                            }
                        })
                });
                if !exact {
                    let reproof = match (purpose.reclaims(), saved, current_witness.as_ref()) {
                        (true, Some(saved), Some(current)) => {
                            match self.checkout_ownership_reproof(
                                purpose.reproof_lane(),
                                session,
                                Path::new(&canonical_path),
                                saved,
                                current,
                                None,
                                deadline,
                            ) {
                                Ok(reproof) => Some(reproof),
                                // The objects are the same but the Git half
                                // refused: a reason of its own, so the
                                // refusal is countable apart from a replaced
                                // checkout.
                                Err(ReproofFailure::Refused(_))
                                    if !matches!(
                                        saved.compare_checkout_identity(current),
                                        crate::events::CheckoutIdentityMatch::Differs(_)
                                    ) =>
                                {
                                    return Ok(unavailable(Reason::OwnershipReproofRefused));
                                }
                                Err(ReproofFailure::Refused(_)) => None,
                                // Unproven for now, not refused: retry.
                                Err(ReproofFailure::Unavailable(_)) => {
                                    return Ok(unavailable(Reason::DeadlineExceeded));
                                }
                            }
                        }
                        _ => None,
                    };
                    let Some(reproof) = reproof else {
                        return Ok(unavailable(Reason::SpawnedWitnessMismatch));
                    };
                    ownership_reproof = Some(reproof);
                }
            }
            if owner_session_id.is_none()
                && session.origin == SessionOrigin::Spawned
                && spawned_instance_witness
                    .as_ref()
                    .is_some_and(|witness| witness.worktree_path == canonical_path)
            {
                owner_session_id = Some(session.id);
            }
            snapshots.push(ClosedArtifactSessionSnapshot {
                id: session.id,
                worktree_path: session.worktree_path.clone(),
                branch: session.branch.clone(),
                origin: session.origin,
                spawned_instance_witness,
            });
        }
        let Some(owner_session_id) = owner_session_id else {
            return Ok(unavailable(Reason::SpawnedOwnerMissing));
        };
        // Marker review may also prove a removed alias against the owner's
        // saved witness: it was verified against the live checkout above, and
        // unlike a fresh observation it shares the predecessor's mount epoch,
        // so a later remount's renumbering does not break the comparison.
        let saved_owner_witness = match purpose {
            ClosedCohortPurpose::Reclaim
            | ClosedCohortPurpose::Retirement
            | ClosedCohortPurpose::CheckoutRemoval => None,
            ClosedCohortPurpose::MarkerReview => snapshots
                .iter()
                .find(|snapshot| snapshot.id == owner_session_id)
                .and_then(|snapshot| snapshot.spawned_instance_witness.clone()),
        };
        let mut retired_predecessors = Vec::new();
        let mut handed_over_predecessors = Vec::new();
        for row in alias_rows {
            if deadline_expired(deadline) {
                return Ok(unavailable(Reason::DeadlineExceeded));
            }
            if row.resolution_error.is_some() {
                return Ok(unavailable(Reason::AliasResolutionFailed));
            }
            let row_path = ResolvedWorktreePath {
                raw: PathBuf::from(&row.raw_path),
                canonical_or_raw: PathBuf::from(&row.canonical_path),
                git_dir: row.git_dir.map(PathBuf::from),
                resolution_errors: Vec::new(),
            };
            match live_worktree_overlap(&resolved_candidate, &row_path) {
                LiveOverlapEvidence::Disjoint => {}
                LiveOverlapEvidence::Overlap
                    if row.cleanup_state == "closed" && group_ids.contains(&row.session_id) => {}
                LiveOverlapEvidence::Overlap
                    if row.cleanup_state == "cleaned"
                        && row.canonical_path == canonical_path
                        && self.replacement_chain_reaches_cohort(
                            row.session_id,
                            &canonical_path,
                            &group_ids,
                        )? =>
                {
                    if !handed_over_predecessors.contains(&row.session_id) {
                        handed_over_predecessors.push(row.session_id);
                    }
                }
                LiveOverlapEvidence::Overlap => {
                    if let Some(current_witness) = current_witness.as_ref() {
                        let owner = sessions
                            .iter()
                            .find(|session| session.id == owner_session_id)
                            .expect("validated cohort owner");
                        let proof_witnesses = std::iter::once(current_witness)
                            .chain(saved_owner_witness.as_ref())
                            .collect::<Vec<_>>();
                        if let Some(predecessor) = self.removed_historical_checkout_alias(
                            row.session_id,
                            owner,
                            &proof_witnesses,
                        )? {
                            if purpose == ClosedCohortPurpose::MarkerReview
                                && !retired_predecessors.iter().any(
                                    |known: &ClosedArtifactSessionSnapshot| {
                                        known.id == predecessor.id
                                    },
                                )
                            {
                                retired_predecessors.push(predecessor);
                            }
                            continue;
                        }
                    }
                    return Ok(unavailable(Reason::AliasOverlapOutsideCohort));
                }
                LiveOverlapEvidence::Unknown => {
                    return Ok(unavailable(Reason::LiveAliasUnknown));
                }
            }
        }

        let index_now = self
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?;
        let index_moved = index_now.as_ref().is_none_or(|current| {
            current.revision != index_state.revision
                || current.alias_refresh_generation != index_state.alias_refresh_generation
        });
        // A scoped review re-proves the pending delta, which may have grown
        // while the cohort was read; otherwise the index must still be complete.
        let index_still_valid = !index_moved
            && if scoped_index_check {
                self.pending_cleanup_delta_spares_checkout(
                    &canonical_path,
                    checkout_git_dir.as_deref(),
                    deadline,
                )?
            } else {
                index_now.is_some_and(|current| current.complete)
            };
        if !index_still_valid {
            return Ok(unavailable(Reason::IndexChanged));
        }
        if self.store().cleanup_witness_revision()? != witness_revision {
            return Ok(unavailable(Reason::WitnessChanged));
        }
        Ok(Available(ClosedArtifactCheckoutCohort {
            worktree: resolved_candidate.canonical_or_raw,
            sessions: snapshots,
            owner_session_id,
            alias_refresh_generation: index_state.alias_refresh_generation,
            retired_predecessors,
            handed_over_predecessors,
            ownership_reproof,
        }))
    }
}
