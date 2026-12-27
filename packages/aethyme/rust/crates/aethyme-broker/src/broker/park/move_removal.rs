//! Moving a parked checkout into the trash.

use super::*;

impl Broker {
    /// The claimed half of a park, with its own Git and open-file budget
    /// ([`PARK_MOVE_BUDGET`]) instead of what the run's deadline has left. A
    /// call that still runs out of time (a Git child stopped at its limit)
    /// still refuses the move: only the budget is fresh, no check is skipped.
    pub(crate) fn park_move(
        &mut self,
        session: &Session,
        plan: &ParkPlan,
        run: &mut super::super::retire::RetireRun,
        deadline: Instant,
    ) -> Result<(), ParkRefusal> {
        if neutered(ParkCheck::MoveBudget) {
            return self.park_under_claim(session, plan, run, deadline);
        }
        let _span = crate::phase_telemetry::span("checkout_park_move_budget");
        let move_deadline = Instant::now() + PARK_MOVE_BUDGET;
        crate::git::without_git_deadline(|| {
            crate::git::with_git_deadline(PARK_MOVE_BUDGET, || {
                self.park_under_claim(session, plan, run, move_deadline)
            })
        })
    }

    /// Under the lifecycle claim: re-check what may have changed since the
    /// judgement, record the parked state, then move the checkout into the
    /// trash. The record is rolled back if the checkout did not move.
    pub(super) fn park_under_claim(
        &mut self,
        session: &Session,
        plan: &ParkPlan,
        run: &mut super::super::retire::RetireRun,
        deadline: Instant,
    ) -> Result<(), ParkRefusal> {
        let worktree = &plan.worktree;
        let _claim = match self.try_claim_worktree_lifecycle("retire") {
            Ok(Some(claim)) => claim,
            Ok(None) | Err(_) => return Err(ParkRefusal::LifecycleBusy),
        };
        match self.store_ref().session(session.id) {
            Ok(current)
                if current.cleanup_state == crate::SessionCleanupState::Open
                    && current.worktree_path == session.worktree_path
                    && current.last_activity_at == session.last_activity_at => {}
            _ => return Err(ParkRefusal::Changed),
        }
        if crate::start_reservation::path_is_reserved(self.main_root(), worktree) {
            return Err(ParkRefusal::StartReserved);
        }
        // `submit prepare` holds this lock shared while it writes; busy means
        // a preparation (or a guarded command) is running in the checkout.
        let _checkout_lock = Self::park_checkout_use_gate(self.main_root(), worktree, true)?;
        if !neutered(ParkCheck::ProcessUse)
            && run
                .process_use_age()
                .is_none_or(|age| age > super::super::strip_idle::PROCESS_USE_FRESH_FOR)
        {
            let fresh = crate::session_holder::retirement_run_process_use_snapshot(
                deadline.saturating_duration_since(Instant::now()),
            );
            match fresh {
                crate::reclaim::OpenFileSnapshot::Complete(_) => {
                    if crate::reclaim::open_file_snapshot_blocker_for_worktree(&fresh, worktree)
                        .is_some()
                    {
                        return Err(ParkRefusal::ProcessUsingCheckout);
                    }
                }
                crate::reclaim::OpenFileSnapshot::Incomplete { .. } => {
                    return Err(ParkRefusal::ProcessUseUnknown);
                }
            }
        }
        // The same commit still, and still the tree the snapshot holds: a
        // change since (a process wrote, a commit landed) keeps the checkout
        // for now, and the next pass snapshots the new state outside the claim.
        let head_now = crate::git::GitRepo::discover(worktree)
            .ok()
            .and_then(|checkout| checkout.head_commit().ok());
        if head_now.as_deref() != Some(plan.head.as_str()) {
            return Err(ParkRefusal::Changed);
        }
        let Some((envelope, tree_hash)) = plan.snapshot.as_ref() else {
            return Err(not_examined("snapshot", &"the park has no snapshot"));
        };
        if !neutered(ParkCheck::ClaimTreeRecheck) {
            match super::super::snapshot::checkout_matches_snapshot(worktree, envelope, tree_hash) {
                Ok(true) => {}
                Ok(false) => return Err(ParkRefusal::Changed),
                Err(error) => return Err(not_examined("claim_tree_hash", &error)),
            }
        }
        let record = ParkedCheckout {
            branch: session.branch.clone(),
            head: plan.head.clone(),
            path: session.worktree_path.clone(),
            parked_at_ms: crate::clock::epoch_ms(),
            snapshot: plan.dirty.then(|| envelope.clone()),
        };
        let id = session.id;
        // A record of a dirty park is the only pointer to its snapshot: when
        // the map is full of them no new park is recorded (and so none made).
        let mut recorded = true;
        crate::warn_unrecorded(
            "record the parked checkout",
            self.update_meta_json(
                CHECKOUT_PARKED_KEY,
                |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                    recorded = insert_parked_bounded(stored, id, record.clone(), PARK_MEMO_MAX);
                },
            ),
        );
        if !recorded {
            return Err(ParkRefusal::RecordsFull);
        }
        if self.parked_checkout(id).as_ref() != Some(&record) {
            // Without its record a parked checkout could not be restored.
            return Err(not_examined("record", &"the parked record was not stored"));
        }
        let current = self
            .store_ref()
            .session(id)
            .map_err(|_| ParkRefusal::Changed)?;
        // The reuse guard of the move decides from a recorded close time,
        // which an open session never has; the park proves the identity
        // itself, under the claim, and tells the guard so.
        let proven = neutered(ParkCheck::IdentityProof)
            || self.checkout_identity_proven(session, worktree, &plan.head);
        let moved = {
            let _span = crate::phase_telemetry::span("checkout_park_move");
            let _proven =
                proven.then(|| super::super::retire::CheckoutIdentityProvenScope::enter(id));
            // The snapshot holds the work, the operation state and the
            // commits only this checkout reaches.
            let _covered = super::super::retire::SnapshotCoversScope::enter(id, false);
            self.remove_checkout_through_trash(&current, worktree, true)
        };
        // Decided by where the checkout is, not by the move's result: a
        // rename that happened but whose registration cleanup failed has
        // parked it all the same.
        if worktree.exists() {
            if let Err(error) = &moved {
                crate::phase_telemetry::attach(
                    "checkout_park_move_failed",
                    serde_json::json!(bounded_cause(&error.to_string())),
                );
            }
            self.forget_parked(id);
            return Err(ParkRefusal::TrashRefused);
        }
        let what = if plan.dirty {
            format!(
                "its unsaved work is in the snapshot {} (its checkout was at {}; ignored files were discarded)",
                super::super::snapshot::snapshot_ref(id),
                plan.head
            )
        } else {
            format!("its work is on branch {} at {}", session.branch, plan.head)
        };
        let note = format!(
            "The checkout of session {id} was parked: {what}, and the folder was freed. `{}` \
             (or any push, submit, exec or other command that writes in it) recreates it at {}{}; \
             {}.",
            self.parked_restore_command(id),
            session.worktree_path,
            if plan.dirty {
                " and puts the unsaved work back"
            } else {
                ""
            },
            if plan.dirty {
                "`finish`, `close` and `cleanup` refuse while that work is unsaved (`--abandon --reason` discards it, recorded; the ref then expires 30 days after close)"
            } else {
                "`finish` closes the session without it; ignored files were discarded"
            }
        );
        if let Err(error) = self.store().record_automation_note(
            crate::session_auto_close::NOTE_SENDER,
            id,
            &note,
            Some(PARK_NOTE_FINGERPRINT),
        ) {
            crate::phase_telemetry::add("checkout_park_note_failed", Duration::ZERO);
            crate::warn_unrecorded::<(), _>("leave the parked checkout note", Err(error));
        }
        Ok(())
    }

    pub(super) fn forget_parked(&self, session_id: i64) {
        crate::warn_unrecorded(
            "drop a parked record",
            self.update_meta_json(
                CHECKOUT_PARKED_KEY,
                |stored: &mut BTreeMap<i64, ParkedCheckout>| {
                    stored.remove(&session_id);
                },
            ),
        );
    }
}
