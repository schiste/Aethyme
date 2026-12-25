//! Removing the checkouts a plan selected.

use super::*;

impl Broker {
    /// Revalidate every proof for each selected checkout, under the lock and
    /// immediately before removal, then remove the ones that still pass.
    pub(crate) fn auto_cleanup_apply(
        &mut self,
        plan: AutoCleanupPlan,
    ) -> Result<AutoCleanupReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("auto_cleanup_apply");
        let AutoCleanupPlan {
            mut report,
            policy,
            upstream,
            selected,
            deadline,
            alias_refresh_generation,
            bound_revalidation,
        } = plan;
        if let Some(expected_alias_generation) = alias_refresh_generation {
            let alias_snapshot_current = self
                .store()
                .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?
                .is_some_and(|state| {
                    state.complete
                        && state.unresolved_rows == 0
                        && state.alias_refresh_generation == expected_alias_generation
                });
            if !alias_snapshot_current {
                report.deferred = report.deferred.saturating_add(selected.len());
                report.assign_kept_codes();
                self.record_auto_cleanup_report(&report)?;
                return Ok(report);
            }
        }
        let Some(upstream) = upstream.filter(|_| !selected.is_empty()) else {
            report.assign_kept_codes();
            self.record_auto_cleanup_report(&report)?;
            return Ok(report);
        };
        let _lifecycle_claim = match self.try_claim_worktree_lifecycle("auto_cleanup") {
            Ok(Some(claim)) => claim,
            Ok(None) => {
                report.deferred = report.deferred.saturating_add(selected.len());
                report.assign_kept_codes();
                self.record_auto_cleanup_report(&report)?;
                return Ok(report);
            }
            Err(error) => {
                report.deferred = report.deferred.saturating_add(selected.len());
                report.kept.push(AutoKeptCheckout {
                    worktree: "<session checkout inventory>".into(),
                    sessions: Vec::new(),
                    reason: format!("could not claim the worktree lifecycle: {error}"),
                    ..Default::default()
                });
                report.assign_kept_codes();
                self.record_auto_cleanup_report(&report)?;
                return Ok(report);
            }
        };
        // One process snapshot for the whole batch, taken after selection so
        // it is as close to removal as it can be. No snapshot keeps all.
        let open_file_snapshot = crate::reclaim::open_file_snapshot_under(Path::new("/"));
        let records = crate::measurement::load_size_records(self.main_root());
        if let Some(alias_generation) = alias_refresh_generation
            && !self.cleanup_cohort_filesystem_aliases_match(alias_generation, deadline)?
        {
            report.deferred = report.deferred.saturating_add(selected.len());
            // Running out of time is not a changed path: say which, so a
            // pass starved of its apply time is visible as such.
            let reason = if deadline_expired(deadline) {
                crate::phase_telemetry::add(
                    "auto_cleanup_alias_verification_deadline",
                    Duration::ZERO,
                );
                "registered checkout paths could not be verified before the deadline; selected checkouts wait for the next pass"
            } else {
                "registered checkout paths changed during filesystem alias verification; cleanup requires a fresh pass"
            };
            report.kept.push(AutoKeptCheckout {
                worktree: "<session checkout inventory>".into(),
                sessions: Vec::new(),
                reason: reason.into(),
                ..Default::default()
            });
            report.assign_kept_codes();
            self.record_auto_cleanup_report(&report)?;
            return Ok(report);
        }
        let mut auto_reconciled = 0_usize;
        let mut attempted_any = false;
        let mut apply_gate_checks = AutoCleanupGateChecks::default();
        // Checkouts whose removal the deletion gate put off.
        let mut deletion_put_off = Vec::new();
        for (candidate, selected_proof) in selected {
            // The first selected checkout always goes, so a pass whose
            // selection spent the budget still converges; the rest wait for
            // a later pass rather than stretching a broker open (#460).
            if attempted_any && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                report.deferred += 1;
                continue;
            }
            attempted_any = true;
            let worktree_text = candidate.worktree.to_string_lossy().into_owned();
            let keep_it = |report: &mut AutoCleanupReport, reason: String| {
                report.kept.push(AutoKeptCheckout {
                    worktree: worktree_text.clone(),
                    sessions: candidate.session_ids(),
                    reason,
                    ..Default::default()
                });
            };
            let mut reclaim_attempt = crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                self.main_root(),
                &candidate.worktree,
            );
            // Markers leaked by killed producers keep a closed checkout
            // forever. Remove the ones the explicit reconcile proof clears,
            // bounded per pass, then look again; the removal below still goes
            // through this strict check.
            if matches!(
                &reclaim_attempt,
                Ok(
                    crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer { .. }
                    )
                )
            ) && auto_reconciled < AUTO_RECONCILE_MAX_CHECKOUTS_PER_PASS
                && !deadline_expired(deadline)
            {
                auto_reconciled += 1;
                if self.auto_reconcile_artifact_use_markers(&candidate, deadline) {
                    reclaim_attempt = crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        self.main_root(),
                        &candidate.worktree,
                    );
                }
            }
            let artifact_use_reclaimer = match reclaim_attempt {
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(reclaimer)) => {
                    reclaimer
                }
                Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(block)) => {
                    let reason = match block {
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended => {
                                "checkout has an active artifact producer; kept the worktree"
                            }
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                                ..
                            } => "checkout has unresolved artifact-use markers; kept the worktree",
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                                "artifact-use protection is unavailable; kept the worktree"
                            }
                        };
                    keep_it(&mut report, reason.into());
                    continue;
                }
                Err(error) => {
                    keep_it(
                        &mut report,
                        format!("artifact-use inventory failed; kept the worktree: {error}"),
                    );
                    continue;
                }
            };
            let _artifact_use_reclaimer = artifact_use_reclaimer;
            if let Some(reason) = crate::reclaim::open_file_snapshot_blocker_for_worktree(
                &open_file_snapshot,
                &candidate.worktree,
            ) {
                keep_it(&mut report, reason);
                continue;
            }
            // Selection is not authority to keep using an old cleanup policy.
            // Recheck under the lifecycle lock for each candidate, including
            // opt-out, newly pinned paths and withdrawn regenerable globs.
            match AutoCleanupPolicy::load(self.main_root()) {
                Ok(current) if current == policy => {}
                Ok(current) => {
                    report.enabled = current.auto_remove;
                    keep_it(
                        &mut report,
                        "cleanup policy changed before removal; create a fresh plan".into(),
                    );
                    continue;
                }
                Err(error) => {
                    report.enabled = false;
                    report.config_error = Some(error.clone());
                    keep_it(
                        &mut report,
                        format!("cleanup policy unreadable before removal: {error}"),
                    );
                    continue;
                }
            }
            // Revalidate every proof now, under the lock, right before removal.
            let mut lease_process_table = LeaseProcessTableSnapshot::default();
            // A fresh gate read for each checkout, under the lifecycle claim.
            let mut gate_witnesses = GateWitnessSnapshot::default();
            let verdict = self.auto_cleanup_verdict(
                &candidate,
                &policy,
                &upstream,
                AutoCleanupVerdictOptions {
                    deep: true,
                    deadline: deadline.filter(|_| bound_revalidation),
                    selected: Some(&selected_proof),
                    lease_process_table: &mut lease_process_table,
                    gate_witnesses: &mut gate_witnesses,
                    // Re-read under the lifecycle claim, never reused.
                    live_index: None,
                },
            );
            apply_gate_checks.absorb(&gate_witnesses.stats);
            let proof = match verdict {
                Ok(proof) => proof,
                Err(NotRemoved::Keep(reason)) => {
                    keep_it(&mut report, format!("changed before removal: {reason}"));
                    continue;
                }
                Err(NotRemoved::Defer) => {
                    report.deferred += 1;
                    continue;
                }
            };
            // Unattended removal takes the machine's single-deleter slot only
            // now, every proof re-read, and checks memory pressure once it
            // holds it. A slot another repository's worker keeps through the
            // bounded wait, or memory pressure, puts this removal off, and
            // the next pass judges the group again: its priority memo entry
            // is dropped (the priority lane takes it first if it is a
            // priority candidate) and the lap cursor is moved back before it
            // (the lap reaches it first if it is not). Foreground callers
            // have no pacer and pass.
            if crate::gc::unattended_pacing::enter_unattended_deletion()
                != crate::gc::unattended_pacing::DeletionGate::Proceed
            {
                report.deferred += 1;
                deletion_put_off.push((
                    worktree_text.clone(),
                    candidate
                        .sessions
                        .iter()
                        .map(|session| session.id)
                        .min()
                        .unwrap_or_default(),
                ));
                continue;
            }
            match self.remove_auto_cleanup_candidate(&candidate, &proof) {
                Ok(()) => {
                    let removed = AutoRemovedCheckout {
                        worktree: worktree_text.clone(),
                        sessions: candidate.session_ids(),
                        branch: Some(candidate.branch().to_string()),
                        head: proof.head.clone(),
                        contained_in: upstream.0.clone(),
                        containing_commit: proof.containing_commit.clone(),
                        proof: proof.proof.clone(),
                        bytes: records
                            .get(&worktree_text)
                            .map(|record| record.bytes)
                            .or_else(|| {
                                candidate.sessions.iter().find_map(|session| {
                                    records.get(&session.worktree_path).map(|r| r.bytes)
                                })
                            }),
                        resumed_interrupted_removal: proof.interrupted_removal_deletions,
                        ownership_reproof: proof.ownership_reproof.map(str::to_string),
                    };
                    let payload = serde_json::to_string(&removed).unwrap_or_default();
                    self.store().append_event(
                        crate::events::BROKER_CLEANUP_AUTO_REMOVED,
                        candidate.sessions.last().map(|session| session.id),
                        Some(&payload),
                    )?;
                    report.removed.push(removed);
                    // The checkout is gone: release the producers' lock first,
                    // then remove its artifact-use layout if no marker is left.
                    drop(_artifact_use_reclaimer);
                    crate::artifact_use_reconcile::release_layout_of_removed_checkout(
                        self.main_root(),
                        &candidate.worktree,
                    );
                }
                Err(error) => keep_it(&mut report, format!("removal failed: {error}")),
            }
        }
        let apply_check_timings = fast_judging::take_check_timings();
        if let Some(lanes) = report.lanes.as_mut() {
            lanes.removal_gate_checks.absorb(&apply_gate_checks);
            lanes.removal_check_timings.absorb(&apply_check_timings);
        }
        report.assign_kept_codes();
        self.note_priority_apply_keeps(&report)?;
        // The report first: it names checkouts already removed, and nothing
        // about ordering the next pass may lose it.
        self.record_auto_cleanup_report(&report)?;
        self.judge_put_off_groups_first(&deletion_put_off)?;
        Ok(report)
    }
}
