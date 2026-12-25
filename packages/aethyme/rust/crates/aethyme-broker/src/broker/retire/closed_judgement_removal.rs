//! The judgement of one closed checkout and its removal.

use super::*;

impl Broker {
    pub(super) fn retire_closed_checkout_inner(
        &mut self,
        session_id: i64,
        run: &mut RetireRun,
    ) -> Result<RetireOutcome, BrokerOpError> {
        use RetireOutcome::Kept;
        if Instant::now() >= run.deadline {
            return Ok(Kept("deadline"));
        }
        let _git_deadline = crate::git::limit_git_until(run.deadline);
        let session = self.store_ref().session(session_id)?;
        let leftover = session.cleanup_state == crate::SessionCleanupState::Cleaned;
        if !session.status.is_closed()
            || !matches!(
                session.cleanup_state,
                crate::SessionCleanupState::Closed | crate::SessionCleanupState::Cleaned
            )
        {
            return Ok(Kept("not_closed"));
        }
        // An adopted checkout is retired only by the lane, only while its
        // session is closed, and only when `[cleanup]
        // retire_adopted_checkouts_after_days` is on.
        let adopted = session.origin == crate::SessionOrigin::Adopted;
        if adopted
            && (leftover
                || run.inline
                || crate::cleanup_whole_setting::RETIRE_ADOPTED_AFTER_DAYS
                    .configured(self.main_root())
                    == 0)
        {
            return Ok(Kept("adopted"));
        }
        let worktree = PathBuf::from(&session.worktree_path);
        match std::fs::symlink_metadata(&worktree) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => return Ok(Kept("checkout_missing")),
        }
        // Judged only through the row that owns the folder at its path
        // (`path_superseded_by`): a cleaned session's leftover only when
        // every row recorded there is cleaned, a closed session's checkout
        // only when no newer row there is closed. Asked before the plan, so
        // a superseded row never pays for one.
        match self.path_superseded(&session) {
            Ok(false) => {}
            Ok(true) => return Ok(Kept("leftover_superseded")),
            Err(_) => return Ok(Kept("open_session_unknown")),
        }
        // A sandboxed process cannot write a snapshot, and nothing is removed
        // without one: no judgement, no snapshot attempt, no deadline
        // override. Another context judges the checkout.
        if crate::sandbox_context::current_process_sandboxed() {
            self.note_sandboxed_stand_down();
            return Ok(Kept("sandboxed_context"));
        }
        let mut deadline =
            super::super::retire_deadline::Deadline::of(&session, crate::clock::epoch_ms());
        if adopted {
            // Nothing that keeps an adopted checkout is ever overridden by age.
            deadline.past = false;
        }
        let _decision = crate::phase_telemetry::span("checkout_retirement_decision");
        if leftover {
            // A folder left behind by a session already recorded as
            // cleaned: only once that session's recorded holder is gone or
            // was never bound (a transient keep; past the deadline the
            // process-use check below still stops a live user).
            let mut holders = crate::session_holder::RecordedHolderProcessTable::default();
            if let Some(code) = self.closed_checkout_holder_keep(&session, &mut holders)
                && let Some(keep) = deadline.transient(code)
            {
                return Ok(keep);
            }
        }
        let adopted_identity = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_ownership");
            if adopted {
                match self.judge_adopted_checkout(&session, &worktree, run.deadline) {
                    Ok(identity) => Some(identity),
                    // Cut short by the lap's deadline: no verdict.
                    Err(_) if Instant::now() >= run.deadline => return Ok(Kept("deadline")),
                    Err(code) => return Ok(Kept(code)),
                }
            } else {
                match self.is_broker_owned_worktree_checked(&session, &worktree) {
                    Ok(true) => None,
                    Ok(false) => return Ok(Kept("not_owned")),
                    Err(_) => return Ok(Kept("ownership_unknown")),
                }
            }
        };
        let sessions_phase = crate::phase_telemetry::span("checkout_retirement_phase_sessions");
        if let Some(code) = run.open_session_keep(session_id, &worktree) {
            if code == "open_session" {
                return Ok(Kept(code));
            }
            if let Some(keep) = deadline.transient(code) {
                return Ok(keep);
            }
        }
        match self
            .store_ref()
            .unreleased_unexpired_leases_for_sessions_at(&[session_id], crate::clock::epoch_ms())
        {
            Ok(leases) if leases.is_empty() => {}
            Ok(_) => {
                // A closed session's implicit (diff-derived) leases describe
                // no intent: `finish` releases them as it closes, and one
                // recorded after the close (15 on the busiest repository,
                // 24 s after a finish) is stale. They are released here;
                // an explicit claim keeps the checkout until the deadline,
                // when the closed session's leases are released too.
                match self.store().release_implicit_leases_of_closed_session(
                    session_id,
                    "closed_session_implicit_lease",
                ) {
                    Ok(released) if released > 0 => crate::phase_telemetry::add(
                        "checkout_retirement_released_closed_session_implicit_leases",
                        std::time::Duration::ZERO,
                    ),
                    Ok(_) => {}
                    Err(_) => {
                        if let Some(keep) = deadline.transient("lease_unknown") {
                            return Ok(keep);
                        }
                    }
                }
                match self
                    .store_ref()
                    .unreleased_unexpired_leases_for_sessions_at(
                        &[session_id],
                        crate::clock::epoch_ms(),
                    ) {
                    Ok(leases) if leases.is_empty() => {}
                    Ok(_) => {
                        if let Some(keep) = deadline.transient("lease_held") {
                            return Ok(keep);
                        }
                        // Released just before the removal, once it is
                        // certain to go ahead.
                        deadline.release_leases = true;
                    }
                    Err(_) => {
                        if let Some(keep) = deadline.transient("lease_unknown") {
                            return Ok(keep);
                        }
                    }
                }
            }
            Err(_) => {
                if let Some(keep) = deadline.transient("lease_unknown") {
                    return Ok(keep);
                }
            }
        }
        let gate_deadline = run.deadline;
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session_id,
            || Instant::now() >= gate_deadline,
            256,
        ) {
            Some(gates) if gates.is_empty() => {}
            Some(_) => {
                if let Some(keep) = deadline.transient("gate_running") {
                    return Ok(keep);
                }
            }
            None => {
                if let Some(keep) = deadline.transient("gates_unknown") {
                    return Ok(keep);
                }
            }
        }
        match self.session_operations_unresolved_ignoring_dead_receipts(session_id) {
            Ok(false) => {}
            Ok(true) => {
                if let Some(keep) = deadline.transient("operation_unresolved") {
                    return Ok(keep);
                }
            }
            Err(_) => {
                if let Some(keep) = deadline.transient("operations_unknown") {
                    return Ok(keep);
                }
            }
        }
        drop(sessions_phase);
        // Hard stops: never overridden, whatever the checkout's age. The
        // run's one open-file observation is asked before any Git call, so a
        // checkout a process holds is kept without one (on a slow volume a
        // Git call took the whole lap: 37 to 45 s for one checkout on the
        // busiest repository). Could not look is not a verdict about this
        // checkout: the caller stops the lap here and retries soon instead
        // of keeping every later checkout as unknown.
        let run_process_use = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_process_use");
            match run.process_use() {
                Ok(snapshot) => snapshot,
                Err(reason) => {
                    run.keep_detail = Some(reason);
                    return retire_hard_stop("process_use_unknown");
                }
            }
        };
        if crate::reclaim::open_file_snapshot_blocker_for_worktree(&run_process_use, &worktree)
            .is_some()
        {
            return retire_hard_stop("process_using_checkout");
        }
        // A producer holding the checkout's lock is a hard stop. Markers of
        // a producer proved gone are not; those of one not proved gone are a
        // transient keep (`artifact_use_unproven`).
        match self.retirement_artifact_use_gate(&worktree, &mut deadline) {
            Ok(reclaimer) => drop(reclaimer),
            Err(outcome) => return Ok(outcome),
        }
        // A worktree lock somebody else placed is their protection.
        if self
            .main_git_common_dir()
            .ok()
            .and_then(|common| {
                crate::checkout_trash::foreign_worktree_lock(&self.repo, &common, &worktree)
            })
            .is_some()
        {
            return retire_hard_stop("worktree_locked");
        }
        let mut orphan = false;
        // A merge, rebase, cherry-pick, revert or bisect in progress, or
        // unmerged index entries, is a transient keep: its state lives in the
        // registration, and the snapshot records it (`git-state/`) and pins
        // the commits it names, so past the deadline it no longer stops the
        // removal.
        {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_operation_state");
            match GitRepo::discover(&worktree).and_then(|checkout| checkout.operation_in_progress())
            {
                Ok(None) => {}
                Ok(Some(_)) => {
                    self.mark_session_in_set(CHECKOUT_RETIREMENT_IN_PROGRESS_KEY, session_id, true);
                    if let Some(keep) = deadline.transient("operation_in_progress") {
                        return Ok(keep);
                    }
                }
                // The lap's deadline cut the Git call short: no verdict.
                Err(_) if Instant::now() >= run.deadline => return Ok(Kept("deadline")),
                // A positively identified orphan of this repository (its Git
                // registration is gone): judged and removed like any other
                // checkout, its state taken with the repository's Git
                // directory standing in for the registration. Its operation
                // state went with the registration.
                Err(_)
                    if !run.inline
                        && !adopted
                        && self
                            .is_orphaned_worktree_of_this_repository_checked(&worktree)
                            .unwrap_or(false) =>
                {
                    orphan = true;
                }
                Err(_) => {
                    if let Some(keep) = deadline.transient("operation_state_unknown") {
                        return Ok(keep);
                    }
                }
            }
        }
        let _run_process_use = RunProcessUseScope::enter(run_process_use);
        // The snapshot, under its own budget and before any claim, so the
        // claimed move keeps all of its time. Any failure is a hard stop:
        // nothing is removed that is not held in `refs/aethyme/snapshots`.
        let snapshot = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_snapshot");
            match self.snapshot_for_retirement_within(
                &session,
                &worktree,
                super::super::snapshot::lap_budget(run.deadline),
            ) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    run.keep_detail = Some(error.to_string());
                    return super::super::retire_deadline::snapshot_failure_outcome(&error);
                }
            }
        };
        let forced = !deadline.overridden.is_empty();
        if forced {
            if !self.retirement_force_enabled() {
                // Report-only: everything was computed, nothing is removed.
                self.record_would_force_retirement(session_id, &deadline);
                return Ok(Kept("would_force"));
            }
            // Paced like the other unattended removals.
            if run.forced >= super::super::retire_deadline::FORCED_PER_RUN
                || matches!(
                    crate::gc::unattended_pacing::unattended_pressure_check(Some(run.deadline)),
                    crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff
                )
            {
                return Ok(Kept("force_paced"));
            }
        } else {
            self.forget_force_record(super::super::retire_deadline::WOULD_FORCE_KEY, session_id);
            // A checkout whose snapshot holds more than HEAD (edits,
            // staged or untracked files) is removed only once enforcement is
            // on: until then reuse is not proven to bring them back for
            // every reader, so report-only means no dirty checkout leaves.
            if !self.retirement_force_enabled() {
                let dirty = super::super::snapshot::holds_more_than_head(&worktree, &snapshot)
                    .unwrap_or(true)
                    || self.snapshot_head_off_branch(&session, &snapshot);
                if dirty {
                    crate::phase_telemetry::add(
                        "checkout_retirement_would_remove_dirty",
                        std::time::Duration::ZERO,
                    );
                    return Ok(Kept("would_remove_dirty"));
                }
            }
        }
        run_before_retire_claim();
        let Some(_claim) = self.try_claim_worktree_lifecycle("retire")? else {
            return Ok(Kept("lifecycle_busy"));
        };
        let recheck = crate::phase_telemetry::span("checkout_retirement_recheck_under_claim");
        let current = self.store_ref().session(session_id)?;
        if !current.status.is_closed()
            || current.cleanup_state != session.cleanup_state
            || current.worktree_path != session.worktree_path
        {
            return Ok(Kept("changed_session"));
        }
        // Normative: the checkout must still be what the snapshot holds. A
        // change since (a process wrote, a commit landed) keeps it for now;
        // the next pass snapshots the new state outside the claim.
        let head = GitRepo::discover(&worktree)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok());
        if !orphan && !snapshot.unborn && head.as_deref() != Some(snapshot.head.as_str()) {
            crate::phase_telemetry::add(
                "checkout_retirement_recheck_mismatch",
                std::time::Duration::ZERO,
            );
            return Ok(Kept("changed_head"));
        }
        // An orphan has no registration to hash through: its state is taken
        // again under the claim (the same recorded head, the repository's Git
        // directory standing in), and must be the state already held.
        let still_held = if orphan {
            self.snapshot_for_retirement_within(
                &session,
                &worktree,
                super::super::snapshot::lap_budget(run.deadline),
            )
            .map(|again| again.working_tree_hash == snapshot.working_tree_hash)
        } else {
            super::super::snapshot::checkout_matches_snapshot(
                &worktree,
                &snapshot.envelope,
                &snapshot.working_tree_hash,
            )
        };
        match still_held {
            Ok(true) => {}
            Ok(false) => {
                crate::phase_telemetry::add(
                    "checkout_retirement_recheck_mismatch",
                    std::time::Duration::ZERO,
                );
                run.keep_detail =
                    Some("the checkout changed after its snapshot was taken".to_owned());
                return Ok(Kept("changed_tree"));
            }
            Err(error) => {
                run.keep_detail = Some(error.to_string());
                return Ok(Kept("changed_tree"));
            }
        }
        // The live producer check again, now holding its lock through the
        // move.
        let _artifact_use = match self.retirement_artifact_use_gate(&worktree, &mut deadline) {
            Ok(reclaimer) => reclaimer,
            Err(outcome) => return Ok(outcome),
        };
        drop(recheck);
        // The run's observation may be minutes old, and the snapshot above
        // alone can take two: look again right before the move unless it is
        // fresh. The move then judges by this one.
        let fresh_use = if run
            .process_use_age()
            .is_none_or(|age| age > super::super::strip_idle::PROCESS_USE_FRESH_FOR)
        {
            let started = Instant::now();
            let fresh = crate::session_holder::retirement_run_process_use_snapshot(
                RETIRE_PROCESS_USE_BUDGET,
            );
            crate::phase_telemetry::add("checkout_retirement_fresh_process_use", started.elapsed());
            match &fresh {
                crate::reclaim::OpenFileSnapshot::Complete(_) => {
                    if crate::reclaim::open_file_snapshot_blocker_for_worktree(&fresh, &worktree)
                        .is_some()
                    {
                        return retire_hard_stop("process_using_checkout");
                    }
                }
                crate::reclaim::OpenFileSnapshot::Incomplete { reason, .. } => {
                    run.keep_detail = Some(reason.clone());
                    return retire_hard_stop("process_use_unknown");
                }
            }
            Some(std::rc::Rc::new(fresh))
        } else {
            None
        };
        let _fresh_use_scope = fresh_use.map(RunProcessUseScope::enter);
        let adopted_jj_workspace = adopted && worktree.join(".jj").exists();
        let moved = {
            let _phase = crate::phase_telemetry::span("checkout_retirement_phase_move");
            let _adopted_move = adopted_identity
                .map(|identity| adopted_scope::AdoptedMoveScope::enter(session_id, identity));
            // The snapshot holds the work, the operation state and the
            // commits only this checkout reaches.
            let _covered = SnapshotCoversScope::enter(
                session_id,
                deadline.overridden.contains(&"holder_alive")
                    || deadline.overridden.contains(&"holder_unknown"),
            );
            let _environments = deadline
                .past
                .then(crate::checkout_trash::BestEffortEnvironmentsScope::enter);
            if orphan {
                self.remove_orphan_checkout_through_trash(&current, &worktree)
            } else {
                self.remove_checkout_through_trash(&current, &worktree, true)
            }
        };
        match moved {
            Ok(()) if !worktree.exists() => {}
            Ok(()) => return Ok(Kept("trash_refused")),
            Err(error) => {
                let reason = error.to_string();
                let code = super::super::retire_deadline::trash_refusal_code(&reason);
                run.keep_detail = Some(reason);
                if super::super::retire_deadline::classify(code)
                    == super::super::retire_deadline::CodeClass::HardStop
                {
                    return retire_hard_stop(code);
                }
                return Ok(Kept(code));
            }
        }
        // The checkout is in the trash either way; a failed record is
        // reconciled by the next run from the tombstone.
        self.record_trashed_session_cleaned(session_id);
        if adopted_jj_workspace {
            // Its workspace name is not the broker's to derive: the orphan
            // lane forgets the workspace, whose working copy is now gone.
            crate::jj_orphan_workspaces::request_pass_soon(self.main_root());
        }
        // The checkout is gone: release the producers' lock first, then
        // remove its artifact-use layout if no marker is left in it.
        drop(_artifact_use);
        crate::artifact_use_reconcile::release_layout_of_removed_checkout(
            self.main_root(),
            &worktree,
        );
        // The closed session's leases go only now that the checkout is gone,
        // so a keep after the claim leaves them as they were.
        if deadline.release_leases {
            match self
                .store()
                .release_all_leases_of_closed_session(session_id, "closed_session_deadline")
            {
                Ok(released) => {
                    for _ in 0..released {
                        crate::phase_telemetry::add(
                            "checkout_retirement_released_leases_at_deadline",
                            std::time::Duration::ZERO,
                        );
                    }
                }
                Err(error) => crate::warn_unrecorded::<(), _>(
                    "release a closed session's leases at the deadline",
                    Err(error),
                ),
            }
        }
        if self.trashed_environments_pending(session_id) {
            deadline.overridden.push("environments_unavailable");
        }
        if forced || !deadline.overridden.is_empty() {
            run.forced += 1;
            self.record_forced_retirement(session_id, &deadline);
            return Ok(RetireOutcome::RetiredForced);
        }
        Ok(RetireOutcome::RetiredClean)
    }
}
