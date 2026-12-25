//! Stripping one checkout.

use super::*;

impl Broker {
    pub(super) fn strip_one_checkout(
        &self,
        session: &Session,
        run: &mut super::super::retire::RetireRun,
        holders: &mut crate::session_holder::RecordedHolderProcessTable,
        deadline: Instant,
        context: StripContext<'_>,
        report: &mut CheckoutStripReport,
    ) -> CheckoutStrip {
        let StripContext {
            venv_markers,
            finishing_caller,
        } = context;
        use CheckoutStrip::Refused;
        if Instant::now() >= deadline {
            return Refused("deadline");
        }
        let _git_deadline = crate::git::limit_git_until(deadline);
        let preconditions = crate::phase_telemetry::span("checkout_strip_preconditions");
        if !session.status.is_closed()
            || !matches!(
                session.cleanup_state,
                crate::SessionCleanupState::Closed | crate::SessionCleanupState::Cleaned
            )
        {
            return Refused("not_closed");
        }
        if session.origin != crate::SessionOrigin::Spawned {
            return Refused("adopted");
        }
        let worktree = PathBuf::from(&session.worktree_path);
        // A retired checkout's tombstone holds nothing to strip.
        if super::super::tombstone::is_checkout_tombstone(&worktree) {
            return Refused("tombstone");
        }
        // Absent only when the filesystem says so; a call that fails any
        // other way is not proof the folder is gone.
        match std::fs::symlink_metadata(&worktree) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => return Refused("not_a_real_directory"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Refused("checkout_missing");
            }
            Err(_) => return Refused("checkout_unreadable"),
        }
        if let Some(code) = run.open_session_keep(session.id, &worktree) {
            return Refused(code);
        }
        match self
            .store_ref()
            .other_open_session_at_path(session.id, &session.worktree_path)
        {
            Ok(false) => {}
            Ok(true) => return Refused("open_session"),
            Err(_) => return Refused("open_session_unknown"),
        }
        // Another row may own the folder. The claim re-checks it
        // (`reused_path_keep`); asked here it costs one indexed read instead
        // of a walk of the checkout (on the busiest repository 10,857 of
        // 12,686 walks in a day ended in this refusal).
        match self
            .store_ref()
            .sessions_at_worktree_path(&session.worktree_path)
        {
            Ok(rows) if path_superseded_by(session, &rows) => {
                return Refused("leftover_superseded");
            }
            Ok(_) => {}
            Err(_) => return Refused("open_session_unknown"),
        }
        let Some(pool) = self.trash_pool_for(session, &worktree) else {
            return Refused("not_owned");
        };
        match self
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session.id], crate::clock::epoch_ms())
        {
            Ok(leases) if leases.is_empty() => {}
            Ok(_) => return Refused("lease_held"),
            Err(_) => return Refused("lease_unknown"),
        }
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session.id,
            || Instant::now() >= deadline,
            256,
        ) {
            Some(gates) if gates.is_empty() => {}
            Some(_) => return Refused("gate_running"),
            None => return Refused("gates_unknown"),
        }
        match self.session_operations_unresolved_since_boot(session.id) {
            Ok(false) => {}
            Ok(true) => return Refused("operation_unresolved"),
            Err(_) => return Refused("operations_unknown"),
        }
        // At `finish`, the recorded holder is usually the agent finishing
        // the session: it is leaving, so it does not keep the checkout (a
        // shell of it still in the checkout does, by the open-file check).
        let holder_is_finishing_caller = finishing_caller.is_some_and(|caller| {
            crate::session_holder::recorded_holder_is(self.store_ref(), session.id, caller)
        });
        if holder_is_finishing_caller {
            crate::phase_telemetry::add(
                "checkout_strip_holder_is_finishing_caller",
                Duration::ZERO,
            );
        } else {
            if let Some(code) = self.closed_checkout_holder_keep(session, holders) {
                return Refused(code);
            }
        }
        drop(preconditions);
        report.checkouts_listed += 1;
        let discover_started = Instant::now();
        let candidates = regenerable_candidates(&worktree, deadline);
        note_discovery_outcome(DiscoveryLane::Closed, &candidates);
        report.discover_ms = report
            .discover_ms
            .saturating_add(elapsed_ms(discover_started));
        let candidates = match candidates {
            Ok(candidates) => candidates,
            Err(_) => return Refused("discovery_failed"),
        };
        report.candidates_found += candidates.len();
        for candidate in &candidates {
            crate::phase_telemetry::add(candidate.kind.found_counter(), Duration::ZERO);
        }
        if candidates.is_empty() {
            crate::phase_telemetry::add("checkout_strip_nothing_found", Duration::ZERO);
            return CheckoutStrip::Done(0);
        }
        // Only a checkout with something to strip pays for the open-file
        // observation (the lane's single one is shared by the whole run).
        let snapshot = match run.process_use() {
            Ok(snapshot) => snapshot,
            Err(_) => return Refused("process_use_unknown"),
        };
        if crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, &worktree).is_some() {
            return Refused("process_using_checkout");
        }
        // The renames, and the cheap proofs right before them, under the
        // lifecycle claim (taken without waiting, so a foreground command
        // never queues behind this pass).
        let _claim = match self.try_claim_worktree_lifecycle("retire") {
            Ok(Some(claim)) => claim,
            Ok(None) | Err(_) => return Refused("lifecycle_busy"),
        };
        let current = match self.store_ref().session(session.id) {
            Ok(current)
                if current.status.is_closed()
                    && current.cleanup_state == session.cleanup_state
                    && current.worktree_path == session.worktree_path =>
            {
                current
            }
            _ => return Refused("changed"),
        };
        if let Some(code) = self.reused_path_keep(&current, &worktree, !holder_is_finishing_caller)
        {
            return Refused(code);
        }
        // The proofs run under the claim, and a foreground `start` or
        // `finish` waits for it: on the busiest repository three proofs ran
        // their `git status` to the pass's deadline (23.7 s) under it while
        // finishes waited 13 to 35 s. Under the claim they get at most
        // `STRIP_PROOF_UNDER_CLAIM_BUDGET`; a proof that runs out is a
        // transient refusal, tried again by the next pass.
        let claim_deadline = deadline.min(Instant::now() + STRIP_PROOF_UNDER_CLAIM_BUDGET);
        let _claim_git_deadline = crate::git::limit_git_until(claim_deadline);
        let stripped = self.prove_and_move(
            StripTarget {
                session_id: session.id,
                worktree: &worktree,
                pool: &pool,
            },
            &candidates,
            claim_deadline,
            venv_markers,
            report,
        );
        if Instant::now() >= claim_deadline && claim_deadline < deadline {
            crate::phase_telemetry::add(
                "checkout_strip_proof_claim_budget_stopped",
                Duration::ZERO,
            );
        }
        CheckoutStrip::Done(stripped.len())
    }
}
