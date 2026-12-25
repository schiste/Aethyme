//! Whether a checkout may be parked.

use super::*;

impl Broker {
    /// Whether `session`'s checkout may be parked now, without changing
    /// anything: the proofs of the module documentation, cheapest first. What
    /// the checkout holds is the snapshot's to say (taken next, by
    /// [`Self::park_checkout`]); the verdict only proves nothing is using it.
    pub(crate) fn park_verdict(
        &self,
        session: &Session,
        run: &mut super::super::retire::RetireRun,
        table: &mut Option<Option<crate::session_holder::ProcessTable>>,
        deadline: Instant,
        now_ms: i64,
    ) -> Result<ParkPlan, ParkRefusal> {
        let _span = crate::phase_telemetry::span("checkout_park_verdict");
        let idle_by_age = matches!(
            session.status,
            crate::SessionStatus::Stale | crate::SessionStatus::Idle
        ) && now_ms.saturating_sub(session.last_activity_at)
            >= PARK_IDLE_AFTER_MS;
        if !neutered(ParkCheck::Stale)
            && !matches!(
                session.status,
                crate::SessionStatus::Stale | crate::SessionStatus::Idle
            )
        {
            return Err(ParkRefusal::NotStale);
        }
        // Idle for the whole window: a holder still alive elsewhere does not
        // block (only a process in the checkout does, below). Before it: the
        // recorded stale status, with the holder gone past the stale grace.
        if !neutered(ParkCheck::Stale) && !idle_by_age {
            if session.status != crate::SessionStatus::Stale {
                return Err(ParkRefusal::NotStale);
            }
            let table = table.get_or_insert_with(crate::session_holder::ProcessTable::snapshot);
            let Some(table) = table.as_ref() else {
                return Err(ParkRefusal::HolderUnknown);
            };
            let (observation, pid) = crate::lease_liveness::observe_holder(
                self.store_ref(),
                session.id,
                Some(table),
                now_ms,
            )
            .map_err(|_| ParkRefusal::HolderUnknown)?;
            let (liveness, evidence) = crate::lease_liveness::classify(
                false,
                &observation,
                pid,
                session.last_activity_at,
                now_ms,
                crate::lease_liveness::LeaseLivenessPolicy::load(self.main_root()),
            );
            if liveness != crate::lease_liveness::LeaseLiveness::Stale || evidence.holds {
                return Err(ParkRefusal::NotStale);
            }
        }
        let worktree = PathBuf::from(&session.worktree_path);
        match std::fs::symlink_metadata(&worktree) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => return Err(ParkRefusal::CheckoutMissing),
        }
        // An unexpired explicit lease keeps its session's checkout until the
        // idle window has passed; parking never releases it.
        if !idle_by_age && !neutered(ParkCheck::ExplicitLease) {
            match self
                .store_ref()
                .unreleased_unexpired_leases_for_sessions_at(&[session.id], now_ms)
            {
                Ok(leases) => {
                    if leases
                        .iter()
                        .any(|lease| lease.kind == crate::types::LeaseKind::Explicit)
                    {
                        return Err(ParkRefusal::ExplicitLease);
                    }
                }
                Err(error) => return Err(not_examined("leases", &error)),
            }
        }
        if self.trash_pool_for(session, &worktree).is_none() {
            return Err(ParkRefusal::NotOwned);
        }
        if !neutered(ParkCheck::WorktreeState) && has_per_worktree_state(&worktree) {
            return Err(ParkRefusal::WorktreeState);
        }
        if !neutered(ParkCheck::Operation) {
            // An operation record carries no checkout data that parking
            // would lose: the session, its branch, its records and the
            // snapshot ref all stay. Idle for the whole window, an
            // unresolved or unknown result is overridden (as retirement's
            // 3-day deadline does) unless the record's owner is still alive:
            // `last_activity_at` moves only with agent-hook activity, so a
            // command queued behind a lock can outlive the window. Before
            // the window it still refuses. The process-use, gate,
            // worktree-state and snapshot checks run regardless.
            match self.operations_unresolved_for_park(session.id) {
                Ok(false) => {}
                Ok(true) if idle_by_age => match self.unresolved_operation_owner_alive(session) {
                    Ok(false) => crate::phase_telemetry::add(
                        "checkout_park_operation_unresolved_overridden",
                        Duration::ZERO,
                    ),
                    Ok(true) => {
                        crate::phase_telemetry::add(
                            "checkout_park_operation_owner_alive_kept",
                            Duration::ZERO,
                        );
                        return Err(ParkRefusal::OperationRunning);
                    }
                    Err(_) => return Err(ParkRefusal::OperationUnknown),
                },
                Ok(true) => return Err(ParkRefusal::OperationRunning),
                Err(_) if idle_by_age => crate::phase_telemetry::add(
                    "checkout_park_operation_unknown_overridden",
                    Duration::ZERO,
                ),
                Err(_) => return Err(ParkRefusal::OperationUnknown),
            }
        }
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session.id,
            || Instant::now() >= deadline,
            256,
        ) {
            Some(gates) if gates.is_empty() => {}
            Some(_) => return Err(ParkRefusal::GateRunning),
            None => return Err(ParkRefusal::GatesUnknown),
        }
        if crate::start_reservation::path_is_reserved(self.main_root(), &worktree) {
            return Err(ParkRefusal::StartReserved);
        }
        if run.open_session_keep(session.id, &worktree).is_some() {
            return Err(ParkRefusal::OpenSession);
        }
        if !neutered(ParkCheck::ProcessUse) {
            let snapshot = run
                .process_use()
                .map_err(|_| ParkRefusal::ProcessUseUnknown)?;
            if crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, &worktree)
                .is_some()
            {
                return Err(ParkRefusal::ProcessUsingCheckout);
            }
        }
        let checkout = crate::git::GitRepo::discover(&worktree)
            .map_err(|error| not_examined("discover", &error))?;
        let head = checkout
            .head_commit()
            .map_err(|error| not_examined("head_commit", &error))?;
        // Someone working by absolute paths leaves no session activity but
        // does leave a reflog entry, a changed file or a new `HEAD`: unsaved
        // work is parked only when none of that is within the window.
        let idle_quiet = idle_by_age && {
            let since = std::time::SystemTime::now()
                .checked_sub(Duration::from_millis(
                    u64::try_from(PARK_IDLE_AFTER_MS).unwrap_or(0),
                ))
                .unwrap_or(std::time::UNIX_EPOCH);
            neutered(ParkCheck::IdleActivity)
                || super::super::strip_idle::recent_file_activity(&worktree, since, deadline)
                    .is_none()
        };
        // Before the snapshot, which costs seconds: a checkout that is busy or
        // holds unproven producer markers is refused now and the lock let go
        // at once. The check under the claim stays.
        drop(Self::park_checkout_use_gate(
            self.main_root(),
            &worktree,
            false,
        )?);
        Ok(ParkPlan {
            head,
            worktree,
            idle_quiet,
            snapshot: None,
            dirty: false,
        })
    }
}
