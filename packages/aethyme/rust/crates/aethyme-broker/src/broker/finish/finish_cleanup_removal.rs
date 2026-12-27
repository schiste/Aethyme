//! The checkout removal a finish runs.

use super::*;

impl Broker {
    pub(in super::super) fn run_finish_cleanup(
        &mut self,
        report: &mut FinishReport,
        session: &Session,
    ) -> Result<(), BrokerOpError> {
        // Walk the checkout before taking the lifecycle claim: on a large tree
        // on a slow volume the walk takes tens of seconds, and every other
        // session's start, finish and cleanup waits on this claim meanwhile.
        // Best effort and short, before the claim: a snapshot that does not
        // finish within the budget is counted and `finish` goes on; the
        // backfill covers kept checkouts.
        if Path::new(&session.worktree_path).exists() {
            self.snapshot_before_removal_within(
                session,
                Path::new(&session.worktree_path),
                super::super::snapshot::FINISH_SNAPSHOT_BUDGET,
            );
        }
        let mut checkout_size = self.measure_checkout_before_lifecycle_claim(session);
        // Acquire before persisting finish's cleanup intent and keep the claim
        // through physical removal. Cleanup calls the already-claimed helper
        // below so this path never tries to acquire its own lock recursively.
        let _lifecycle_claim = self.claim_worktree_lifecycle()?;
        let checkout_cleanup_request = self.checkout_cleanup_request_policy(session);
        let current_session = self.store.session(report.session_id)?;
        super::super::cleanup::ensure_lifecycle_session_unchanged(
            report.session_id,
            session,
            &current_session,
        )?;
        let session = &current_session;
        let worktree_path = PathBuf::from(&session.worktree_path);
        // The plan reads the walk above as a recorded size. The size only
        // feeds the reported `reclaimed_bytes`; eligibility never reads it,
        // and the path cannot have changed: the session check above refuses.
        let item = {
            let _span = crate::phase_telemetry::span("finish_claim_cleanup_plan");
            self.cleanup_item_scanned(session, crate::SizeScan::Recorded, &mut checkout_size)?
        };
        report.cleanup_safe = item.as_ref().is_none_or(|item| item.eligible());
        let recovery_retry =
            !report.cleanup_safe && self.interrupted_finish_cleanup_proof(session).is_some();
        report.cleanup_safe |= recovery_retry;
        if !report.cleanup_safe {
            self.record_finish_keep(report.session_id, "cleanup_plan_unsafe");
            report.status = FinishStatus::Closed;
            report.cleanup.requested = true;
            report.cleanup.recovery_action =
                item.as_ref().map(|item| item.force_cleanup_command.clone());
            report.summary = format!(
                "session {} is closed, but physical cleanup is not proven safe",
                report.session_id
            );
            report.warnings.push(
                "retained artifacts are not fully represented; inspect the cleanup plan before any force cleanup"
                    .into(),
            );
            self.finalize_finish_report(report);
            let handoff_result = self.record_finished_handoff(report);
            drop(_lifecycle_claim);
            if checkout_cleanup_request.is_some() {
                self.wake_checkout_cleanup_after_close(report.session_id, &mut report.cleanup);
            }
            handoff_result?;
            return Ok(());
        }
        let worktree_present = worktree_path.exists();
        let branch_present = item
            .as_ref()
            .and_then(|item| item.branch_tip.as_ref())
            .is_some();
        report.cleanup.requested = true;
        report.cleanup.attempted = true;
        report.cleanup.reclaimed_bytes = item
            .as_ref()
            .and_then(|item| item.estimated_bytes)
            .unwrap_or(0);
        report.cleanup.branch_ref = item.as_ref().map(|item| item.branch_ref.clone());
        report.cleanup.branch_tip = item.as_ref().and_then(|item| item.branch_tip.clone());
        report.cleanup.recovery_action = Some(format!(
            "aethyme broker finish cleanup {}",
            report.session_id
        ));

        // The ownership re-proof `finish` itself needed to record its
        // recovery proof (the spawn witness predates a remount). Reported
        // even when the removal that follows is clean and needs none.
        let mut finish_reproof: Option<&'static str> = None;
        if !recovery_retry {
            let _span = crate::phase_telemetry::span("finish_claim_recovery_proof");
            let spawned_witness = if session.origin == SessionOrigin::Spawned {
                self.store()
                    .spawned_worktree_instance_witness(session.id)
                    .ok()
                    .flatten()
            } else {
                None
            };
            let recovery_proof =
                if session.origin == SessionOrigin::Spawned && worktree_present && branch_present {
                    GitRepo::discover(&worktree_path)
                        .ok()
                        .and_then(|checkout| {
                            checkout.finish_cleanup_recovery_proof(&format!(
                                "refs/heads/{}",
                                session.branch
                            ))
                        })
                        .and_then(|mut proof| {
                            let witness = spawned_witness.as_ref()?;
                            if !proof.matches_spawned_instance(witness) {
                                // The spawn witness predates a remount: only
                                // the ownership re-proof every deletion lane
                                // shares may accept other device numbers. It
                                // judges the session as the cleanup start
                                // below records it under this same lifecycle
                                // claim (closed, cleanup pending), since this
                                // proof is written by that very transition.
                                let mut closing = session.clone();
                                closing.status = SessionStatus::Cleaned;
                                closing.cleanup_state = crate::SessionCleanupState::Closed;
                                let deadline = self.landing_deadline.get().unwrap_or_else(|| {
                                    std::time::Instant::now() + FINISH_REPROOF_BUDGET
                                });
                                proof.ownership_reproof = Some(
                                    self.checkout_ownership_reproof(
                                        crate::auto_cleanup::OwnershipReproofLane::Finish,
                                        &closing,
                                        &worktree_path,
                                        witness,
                                        &proof.instance_witness(),
                                        None,
                                        Some(deadline),
                                    )
                                    .ok()?,
                                );
                            }
                            if item.as_ref().and_then(|item| item.branch_tip.as_deref())
                                != Some(proof.branch_tip.as_str())
                            {
                                return None;
                            }
                            let policy = crate::AutoCleanupPolicy::load(self.main_root()).ok()?;
                            proof.disposable_ignored_root_prefixes =
                                crate::auto_cleanup::disposable_ignored_directory_prefixes(
                                    &worktree_path,
                                    &policy,
                                )
                                .ok()?;
                            proof.schema_version = 3;
                            Some(proof)
                        })
                } else {
                    None
                };
            finish_reproof = recovery_proof
                .as_ref()
                .and_then(|proof| proof.ownership_reproof);
            let start_payload = crate::events::session_finish_cleanup_started_payload_with_proof(
                worktree_present,
                branch_present,
                recovery_proof.as_ref(),
            );
            self.store.begin_finish_cleanup_with_cleanup_request(
                report.session_id,
                &start_payload,
                checkout_cleanup_request.map(|request| request.grace_hours),
                checkout_cleanup_request.is_some_and(|request| request.compact_checkout),
            )?;
        }
        let cleanup_session = self.store.session(report.session_id)?;
        self.cleanup_ownership_reproof.set(None);
        // `finish --timeout` bounds the checks that decide whether to close.
        // Once closed, reclaiming the worktree runs to completion: killing a
        // `git worktree remove` of a multi-gigabyte tree halfway leaves an
        // orphaned directory instead of a faster answer.
        let removal = crate::phase_telemetry::span("finish_claim_removal");
        // The checkout this claim just proved clean and delivered leaves the
        // pool by one rename into the trash (`finish_retire_move`); the
        // deleter removes it later, once no process uses it.
        let finish_retirement =
            super::super::retire::FinishRetirementScope::enter(report.session_id);
        let removed = crate::git::without_git_deadline(|| {
            self.cleanup_without_archive_under_lifecycle_claim(&cleanup_session, false)
        });
        drop(finish_retirement);
        drop(removal);
        if removed.is_err() {
            self.record_finish_keep(report.session_id, "removal_failed");
        }
        match removed {
            Ok(()) => {
                report.status = FinishStatus::Cleaned;
                report.cleanup.completed = true;
                // The removal reports the re-proof a resumed interrupted
                // cleanup needed; otherwise the one `finish` made above.
                report.cleanup.ownership_reproof = self
                    .cleanup_ownership_reproof
                    .take()
                    .or(finish_reproof)
                    .map(str::to_string);
                report.cleanup.worktree_removed = worktree_present && !worktree_path.exists();
                report.cleanup.branch_removed = branch_present
                    && report
                        .cleanup
                        .branch_ref
                        .as_deref()
                        .is_some_and(|branch| self.repo.resolve_ref(branch).is_none());
                report.cleanup.failure = None;
                report.cleanup.recovery_action = None;
                report.summary = format!(
                    "session {} closed and reclaimed {} bytes",
                    report.session_id, report.cleanup.reclaimed_bytes
                );
                report.next_commands.clear();
            }
            Err(error) => {
                report.status = FinishStatus::Closed;
                report.cleanup.completed = false;
                report.cleanup.ownership_reproof = finish_reproof.map(str::to_string);
                report.cleanup.worktree_removed = worktree_present && !worktree_path.exists();
                report.cleanup.branch_removed = branch_present
                    && report
                        .cleanup
                        .branch_ref
                        .as_deref()
                        .is_some_and(|branch| self.repo.resolve_ref(branch).is_none());
                report.cleanup.failure = Some(error.to_string());
                report.summary = format!(
                    "session {} closed; physical cleanup needs recovery",
                    report.session_id
                );
                report.warnings.push(format!(
                    "physical cleanup did not complete: {error}; retained artifacts remain represented"
                ));
                report.next_commands.clear();
                report.next_commands.push(format!(
                    "aethyme broker finish cleanup {}",
                    report.session_id
                ));
            }
        }
        self.finalize_finish_report(report);
        let handoff_result = self.record_finished_handoff(report);
        drop(_lifecycle_claim);
        if checkout_cleanup_request.is_some() {
            self.wake_checkout_cleanup_after_close(report.session_id, &mut report.cleanup);
        }
        handoff_result?;
        Ok(())
    }
}
