//! Removing one checkout under the lifecycle claim.

use super::*;

impl Broker {
    pub(super) fn cleanup_under_lifecycle_claim_with_status_limits(
        &mut self,
        session: &Session,
        force: bool,
        archive_guard: Option<CleanupArchiveGuard<'_>>,
        status_limits: CleanupStatusLimits,
    ) -> Result<(), BrokerOpError> {
        let session_id = session.id;
        // Physical removal is only valid after an explicit terminal
        // transition. In particular, --force cannot turn an open session's
        // checkout into a cleanup candidate.
        if !session.status.is_closed()
            || session.cleanup_state != crate::SessionCleanupState::Closed
        {
            return Err(BrokerOpError::CleanupSessionNotTerminal {
                id: session_id,
                state: format!(
                    "status={}, cleanup_state={}",
                    session.status.as_str(),
                    session.cleanup_state.as_str()
                ),
            });
        }
        let _session_commit_claim =
            crate::file_lock::try_acquire_session_commit_lock(self.main_root(), session_id)
                .map_err(|source| BrokerOpError::DirtyWorktree {
                    id: session_id,
                    reason: format!(
                        "the session-local commit lane is busy or unavailable; preserved the worktree: {source}"
                    ),
                })?;
        let worktree_path = PathBuf::from(&session.worktree_path);
        // Report the live owner before an eligibility verdict can turn the
        // same protection into a generic dirty-content refusal. The lifecycle
        // claim remains held and destructive branches repeat this guard.
        self.refuse_live_checkout(session_id, &worktree_path)?;
        let artifact_use_reclaimer = if worktree_path_is_real_directory(&worktree_path, session_id)?
        {
            match crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_exited_producers(
                self.main_root(),
                &worktree_path,
            ) {
                Ok((
                    crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reclaimer),
                    passed,
                )) => {
                    if passed > 0 {
                        crate::phase_telemetry::add(
                            "cleanup_artifact_markers_passed",
                            std::time::Duration::ZERO,
                        );
                    }
                    Some(reclaimer)
                }
                Ok((
                    crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable,
                    ),
                    _,
                )) => {
                    #[cfg(not(unix))]
                    {
                        if archive_guard.is_some_and(|guard| guard.expected_cohort().is_some()) {
                            return Err(BrokerOpError::CleanupArtifactUseRetained {
                                id: session_id,
                                reason:
                                    "artifact-use protection is unavailable; preserved the worktree"
                                        .into(),
                            });
                        }
                        // Keep the pre-existing explicit cleanup contract on
                        // targets that cannot run the artifact-use protocol.
                        // Automatic compact cleanup remains fail-closed above.
                        None
                    }
                    #[cfg(unix)]
                    {
                        return Err(BrokerOpError::CleanupArtifactUseRetained {
                            id: session_id,
                            reason:
                                "artifact-use protection is unavailable; preserved the worktree"
                                    .into(),
                        });
                    }
                }
                // A live producer holds the checkout's lock: a hard stop.
                Ok((
                    crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended,
                    ),
                    _,
                )) => {
                    return Err(BrokerOpError::CleanupArtifactUseRetained {
                        id: session_id,
                        reason: "an artifact producer is active; preserved the worktree".to_owned(),
                    });
                }
                // Markers of a producer proved gone protect nothing the
                // snapshot does not hold (managed artifacts are regenerable),
                // and the retirement decision passes them the same way. A
                // marker whose producer is not proved gone (no recorded
                // process identity, a live process group, legacy state) is
                // a refusal: the checkout is kept.
                Ok((
                    crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                            ..
                        },
                    ),
                    _,
                )) => {
                    crate::phase_telemetry::add(
                        "cleanup_artifact_use_unproven",
                        std::time::Duration::ZERO,
                    );
                    return Err(BrokerOpError::CleanupArtifactUseRetained {
                        id: session_id,
                        reason: "an artifact marker's producer is not proved gone (no recorded process identity, a live process group, or legacy state); preserved the worktree".to_owned(),
                    });
                }
                Err(source) => {
                    return Err(BrokerOpError::CleanupArtifactUseRetained {
                        id: session_id,
                        reason: format!(
                            "artifact-use state could not be verified; preserved the worktree: {source}"
                        ),
                    });
                }
            }
        } else {
            None
        };
        let _artifact_use_reclaimer = artifact_use_reclaimer;
        if archive_guard.is_some_and(|guard| guard.plan().target_origin != session.origin) {
            return Err(BrokerOpError::CleanupResolveRefused {
                id: session_id,
                reason: "the archived target origin no longer matches the registered session"
                    .into(),
            });
        }
        if archive_guard.is_some()
            && session.origin != SessionOrigin::Spawned
            && !archive_guard.is_some_and(|guard| guard.is_retirement() && guard.permits_adopted())
        {
            return Err(BrokerOpError::CleanupResolveRefused {
                id: session_id,
                reason:
                    "only an explicitly adopted retirement plan may archive an adopted checkout"
                        .into(),
            });
        }
        if !force
            && let Some(proof) = self.interrupted_finish_cleanup_proof_in_lane(
                session,
                status_limits,
                crate::auto_cleanup::OwnershipReproofLane::Finish,
            )
        {
            return self.resume_interrupted_finish_cleanup(session, &proof, status_limits);
        }
        if !force
            && let Some(proof) = self.interrupted_finish_orphan_cleanup_proof_in_lane(
                session,
                crate::auto_cleanup::OwnershipReproofLane::Finish,
            )
        {
            return self.resume_interrupted_finish_orphan_cleanup(session, &proof);
        }
        let retirement_adopted =
            archive_guard.is_some_and(|guard| guard.is_retirement() && guard.permits_adopted());
        if session.origin == SessionOrigin::Adopted && !retirement_adopted {
            if worktree_path_is_real_directory(&worktree_path, session_id)? {
                if !force {
                    let targets = self.cleanup_delivery_targets()?;
                    let mut landing_cache = crate::representation::LandingVerdictCache::default();
                    let (disposition, reason, _) = self.cleanup_eligibility_with_status_limits(
                        session_id,
                        &worktree_path,
                        &targets,
                        &mut landing_cache,
                        status_limits,
                    )?;
                    if disposition != CleanupDisposition::Eligible {
                        return Err(BrokerOpError::DirtyWorktree {
                            id: session_id,
                            reason,
                        });
                    }
                }
                self.refuse_live_checkout(session_id, &worktree_path)?;
                self.remove_registered_checkout(session, &worktree_path, force)?;
            }
            require_worktree_path_absent(&worktree_path, session_id)?;
            self.mark_removed_checkout_sessions_cleaned(&[session_id], session_id)?;
            drop(_artifact_use_reclaimer);
            crate::artifact_use_reconcile::release_layout_of_removed_checkout(
                self.main_root(),
                &worktree_path,
            );
            return Ok(());
        }
        // Recorded sizes, not a walk: removal needs the provenance verdict,
        // not the byte count, and a walk here only widens the window between
        // the live-checkout check below and the removal.
        let mut records = crate::measurement::SizeRecords::default();
        let item = if archive_guard.is_some_and(|guard| guard.preserves_branch(session)) {
            None
        } else if let Some(archive_guard) = archive_guard {
            self.cleanup_item_for_recovery_archive_with_limits(
                session,
                crate::SizeScan::Recorded,
                &mut records,
                status_limits,
                &archive_guard.plan().delivery_targets,
                archive_guard.permits_adopted(),
            )?
        } else {
            self.cleanup_item_scanned_with_limits(
                session,
                crate::SizeScan::Recorded,
                &mut records,
                status_limits,
            )?
        };
        if !force
            && let Some(item) = item.as_ref()
            && !item.eligible()
        {
            let inspection = if item.inspection_commands.is_empty() {
                String::new()
            } else {
                format!(
                    "; inspect first with: {}",
                    item.inspection_commands.join("; ")
                )
            };
            return Err(BrokerOpError::DirtyWorktree {
                id: session_id,
                reason: format!(
                    "{}{}; exact discard command: {}",
                    item.reason, inspection, item.force_cleanup_command
                ),
            });
        }

        let mut removed_orphan_branch = None;
        let mut removed_checkout_session_ids = vec![session_id];
        let retained_path_present = worktree_path_is_real_directory(&worktree_path, session_id)?;
        // A retired checkout's tombstone is no checkout to remove: Git has
        // no registration for it and its saved work lives elsewhere. The
        // path reads as gone and the tombstone stays for the retirement
        // lane to expire.
        let retained_tombstone =
            retained_path_present && tombstone_at_checkout_path(&worktree_path);
        let retained_checkout_present = retained_path_present && !retained_tombstone;
        if archive_guard.is_some() && !retained_checkout_present {
            return Err(BrokerOpError::CleanupResolveRefused {
                id: session_id,
                reason: "the archived checkout is no longer present for content revalidation; preserved the session branch and archive".into(),
            });
        }
        if retained_checkout_present {
            self.refuse_live_checkout(session_id, &worktree_path)?;
            if let Some(archive_guard) = archive_guard {
                let archived_plan = archive_guard.plan();
                let archive_path = archive_guard.archive_path();
                let _archive_deadline = crate::git::limit_git_until(status_limits.deadline);
                let replan_span =
                    crate::phase_telemetry::span("recovery_archive_apply_replan_under_claim");
                let current = if archive_guard.is_retirement() {
                    self.cleanup_resolve_retirement_revalidation_plan(
                        session_id,
                        archive_guard.permits_adopted(),
                        archived_plan.retirement_witness_sha256.as_deref(),
                        status_limits.deadline,
                    )?
                } else {
                    self.cleanup_resolve_revalidation_plan(session_id)?
                };
                drop(replan_span);
                if current.digest != archived_plan.digest
                    || current.target_origin != session.origin
                    || archived_plan.target_origin != session.origin
                    || current.checkout_branch_ref != archived_plan.checkout_branch_ref
                    || current.checkout_branch_tip != archived_plan.checkout_branch_tip
                {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "worktree contents or ignored cleanup policy changed after archive verification; the archive was kept and the worktree remains in place; review a new resolve plan before retrying".into(),
                    });
                }
                // A bundle omits commits reachable from its reviewed delivery
                // targets. Each prerequisite must remain rooted in current
                // delivery history; local object existence alone is insufficient.
                {
                    let _deadline = crate::git::limit_git_until(status_limits.deadline);
                    for prerequisite in &archived_plan.delivery_targets {
                        let mut retained = false;
                        let mut unavailable = None;
                        for target in crate::cleanup_resolve::delivery_targets_prefer_exact(
                            prerequisite,
                            &current.delivery_targets,
                        ) {
                            match self.repo_handle().is_ancestor_checked(prerequisite, target) {
                                Ok(true) => {
                                    retained = true;
                                    break;
                                }
                                Ok(false) => {}
                                Err(error) => unavailable = Some(error.to_string()),
                            }
                        }
                        if !retained {
                            return Err(BrokerOpError::CleanupResolveRefused {
                                id: session_id,
                                reason: match unavailable {
                                    Some(error) => format!("archive prerequisite reachability could not be verified; the archive and checkout were preserved: {error}"),
                                    None => "archive prerequisites are no longer retained by current delivery history; the archive and checkout were preserved".into(),
                                },
                            });
                        }
                    }
                }
                let _verify_span =
                    crate::phase_telemetry::span("recovery_archive_apply_verify_under_claim");
                crate::cleanup_resolve::verify_recovery_archive_for_plan(
                    self.repo_handle(),
                    archive_path,
                    archived_plan,
                )
                .map_err(|reason| BrokerOpError::CleanupResolveRefused {
                    id: session_id,
                    reason: format!(
                        "the archive could not be reverified before worktree removal; the archive and worktree remain in place: {reason}"
                    ),
                })?;
            }
            if let Some(archive_guard) = archive_guard
                && let Some(expected_cohort) = archive_guard.expected_cohort()
            {
                let archived_worktree = Path::new(&archive_guard.plan().worktree_path);
                if archived_worktree != worktree_path {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "the cleanup cohort path no longer matches the archived checkout"
                            .into(),
                    });
                }
                let current_cohort = self.closed_artifact_checkout_cohort_for_retirement(
                    expected_cohort.owner_session_id(),
                    archived_worktree,
                    Some(status_limits.deadline),
                )?;
                if current_cohort.as_ref() != Some(expected_cohort) {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "the closed checkout cohort changed after archive verification; the archive and checkout were preserved".into(),
                    });
                }
                if expected_cohort.owner_session_id() != session_id {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "the archived session is no longer the owner of its closed checkout cohort; the archive and checkout were preserved".into(),
                    });
                }
                if !self.cleanup_cohort_filesystem_aliases_match(
                    expected_cohort.alias_refresh_generation(),
                    Some(status_limits.deadline),
                )? {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "the registered checkout alias inventory changed or could not be rechecked after archive verification; the archive and checkout were preserved".into(),
                    });
                }
                let cleanup_policy = crate::AutoCleanupPolicy::load(self.main_root()).map_err(
                    |reason| BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: format!(
                            "automatic checkout cleanup policy could not be rechecked; the archive and checkout were preserved: {reason}"
                        ),
                    },
                )?;
                if !cleanup_policy.auto_remove || cleanup_policy.is_pinned(archived_worktree) {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: if cleanup_policy.auto_remove {
                            "the checkout is now pinned by cleanup policy; the archive and checkout were preserved".into()
                        } else {
                            "automatic checkout removal is now disabled; the archive and checkout were preserved".into()
                        },
                    });
                }
                let open_file_snapshot = crate::reclaim::open_file_snapshot_under(Path::new("/"));
                if let Some(reason) = crate::reclaim::open_file_snapshot_blocker_for_worktree(
                    &open_file_snapshot,
                    archived_worktree,
                ) {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: format!(
                            "the checkout has active or unverified process use; the archive and checkout were preserved: {reason}"
                        ),
                    });
                }
                removed_checkout_session_ids = expected_cohort.session_ids();
            }
            if self.is_orphaned_worktree_of_this_repository_checked(&worktree_path)? {
                if archive_guard.is_some_and(|guard| guard.preserves_branch(session)) {
                    return Err(BrokerOpError::CleanupResolveRefused {
                        id: session_id,
                        reason: "the archived checkout became an orphan; preserving its registered branch and checkout for recovery".into(),
                    });
                }
                removed_orphan_branch = Some(self.remove_proven_orphan_worktree(
                    session,
                    item.as_ref(),
                    &worktree_path,
                    force,
                )?);
            } else {
                // After a verified recovery archive the checkout goes into
                // the trash in O(1) and the deleter unlinks it. A plain
                // `finish`/cleanup keeps Git's removal in this slice; the
                // retirement lane owns everything it leaves behind.
                if let Some(archive_guard) = archive_guard {
                    // The verified archive's bundle carries these commits:
                    // they need no pin to survive the checkout.
                    let plan = archive_guard.plan();
                    let _archived = super::super::retire::ArchivedCommitsScope::enter(
                        std::iter::once(plan.head.clone())
                            .chain(plan.branch_tip.clone())
                            .chain(plan.checkout_branch_tip.clone())
                            .chain(plan.unlanded_commits.iter().cloned())
                            .collect(),
                    );
                    // Somebody else made an adopted checkout, so its row does
                    // not admit the move. The owner reviewed this plan and it
                    // was made again under this claim: admit exactly the
                    // folder it is about. Without that, Git deleted the whole
                    // tree here, for up to 10 minutes, while every start and
                    // submit waited on the claim.
                    let adopted = session.origin == SessionOrigin::Adopted;
                    let jj_workspace = adopted && worktree_path.join(".jj").exists();
                    let identity = adopted
                        .then(|| self.main_git_common_dir().ok())
                        .flatten()
                        .and_then(|common_dir| {
                            super::super::retire::AdoptedIdentity::read(
                                &self.repo,
                                &common_dir,
                                &worktree_path,
                            )
                            .ok()
                        });
                    let _adopted_move = identity.map(|identity| {
                        super::super::retire::AdoptedMoveScope::enter(session_id, identity)
                    });
                    self.remove_checkout_through_trash(session, &worktree_path, force)?;
                    if jj_workspace {
                        // Its workspace name is not the broker's to derive.
                        crate::jj_orphan_workspaces::request_pass_soon(self.main_root());
                    }
                } else if super::super::retire::in_finish_retirement(session_id) {
                    // `finish` just proved this checkout clean and delivered
                    // under this claim: one rename into the trash instead of
                    // `git worktree remove` deleting it here (a median 48 s
                    // with every start and finish waiting on this claim).
                    // A move that fails falls back to Git's removal, exactly
                    // as before. A refused preparation (an operation in
                    // progress, reflog commits that could not be pinned) does
                    // not: the checkout is kept and the refusal reported,
                    // since the registration Git's removal drops is what
                    // holds that state.
                    let moved = {
                        let _span = crate::phase_telemetry::span("finish_retire_move");
                        self.remove_checkout_through_trash_classified(
                            session,
                            &worktree_path,
                            force,
                        )
                    };
                    if let Err(failure) = moved {
                        if !failure.git_fallback {
                            crate::phase_telemetry::add(
                                "finish_retire_preparation_refused",
                                std::time::Duration::ZERO,
                            );
                            return Err(failure.error);
                        }
                        crate::phase_telemetry::add(
                            "finish_retire_git_fallback",
                            std::time::Duration::ZERO,
                        );
                        crate::warn_unrecorded::<(), _>(
                            "move a finished checkout into the trash",
                            Err(failure.error),
                        );
                        self.remove_registered_checkout(session, &worktree_path, force)?;
                    }
                } else {
                    self.remove_registered_checkout(session, &worktree_path, force)?;
                }
            }
        }
        if !(retained_tombstone && tombstone_at_checkout_path(&worktree_path)) {
            require_worktree_path_absent(&worktree_path, session_id)?;
        }
        if let Some((branch_ref, branch_tip)) = removed_orphan_branch.as_ref() {
            self.refuse_live_checkout(session_id, &worktree_path)?;
            self.ensure_orphan_branch_not_checked_out(session_id, branch_ref, branch_tip, None)?;
        }
        if let Some(branch_tip) = item.and_then(|item| item.branch_tip)
            && session.origin == SessionOrigin::Spawned
            && !archive_guard.is_some_and(|guard| guard.preserves_branch(session))
        {
            self.repo
                .delete_branch_ref_checked(&session.branch, &branch_tip)?;
        }
        self.mark_removed_checkout_sessions_cleaned(&removed_checkout_session_ids, session_id)?;
        drop(_artifact_use_reclaimer);
        crate::artifact_use_reconcile::release_layout_of_removed_checkout(
            self.main_root(),
            &worktree_path,
        );
        Ok(())
    }
}
