//! The compaction pass over the cohort.

use super::*;

impl Broker {
    /// One compact-maintenance pass without a host deleter pin: catch the
    /// index up within what is left before `deadline`, then run
    /// [`Self::auto_compact_checkout_recovery_pass_indexed`].
    #[cfg(test)]
    pub(in super::super) fn auto_compact_checkout_recovery_pass(
        &mut self,
        deadline: Instant,
    ) -> Result<(), BrokerOpError> {
        self.compact_checkout_index_catch_up(deadline.saturating_duration_since(Instant::now()))?;
        self.auto_compact_checkout_recovery_pass_indexed(deadline)
    }

    /// Run one detached compact-maintenance pass over the index
    /// [`Self::compact_checkout_index_catch_up`] left. It never walks the
    /// index: an index that is not complete under the GC lock defers the
    /// pass. The indexed inventory and candidate cursor are consumed within
    /// the same reserved pass. Each attempt rebuilds its cohort and keeps the
    /// full archive reserve; the batch and worker lifetime remain bounded
    /// independently.
    pub(in super::super) fn auto_compact_checkout_recovery_pass_indexed(
        &mut self,
        deadline: Instant,
    ) -> Result<(), BrokerOpError> {
        let retention = load_retention_policy(self.main_root())?;
        if !retention.compact_closed_worktrees {
            return Ok(());
        }
        if deadline.saturating_duration_since(Instant::now())
            < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET
        {
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_reserve_unavailable",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        }

        let request_generation = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_REQUESTED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let completed_generation = self
            .artifact_sweep_meta_get(AUTO_COMPACT_BACKFILL_COMPLETED_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let backfill_pending = request_generation > completed_generation;
        let root = self.main_root().to_path_buf();
        let Ok(gc_lock) = GcLock::acquire(&root) else {
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_gc_lock_busy",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        };

        // Leave the helper's minimum archive/removal reserve untouched while
        // bounded stock pages run.
        let refresh_deadline = deadline
            .checked_sub(crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET)
            .unwrap_or(deadline);
        let refreshed_index = self
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?;
        let Some(index_state) = refreshed_index.filter(|state| {
            state.complete && state.unresolved_rows == 0 && state.pending_dirty_rows == 0
        }) else {
            drop(gc_lock);
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_alias_index_incomplete",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        };

        let mut scheduled = 0usize;
        let backfill_complete = if backfill_pending {
            let (complete, count) = self.seed_compact_checkout_backfill_pagewise(
                request_generation,
                index_state.high_water_session_id,
                refresh_deadline,
                retention.closed_worktree_grace_hours,
            )?;
            scheduled = scheduled.saturating_add(count);
            complete
        } else {
            true
        };
        drop(gc_lock);

        if !backfill_complete {
            self.artifact_sweep_meta_set(
                AUTO_COMPACT_BACKFILL_RETRY_AFTER_KEY,
                &now_ms()
                    .saturating_add(AUTO_COMPACT_BACKFILL_RETRY_MS)
                    .to_string(),
            )?;
        }
        if deadline.saturating_duration_since(Instant::now())
            < crate::auto_cleanup::AUTO_COMPACTION_MIN_BUDGET
        {
            return self.defer_auto_compact_checkout_worker(
                "compact_checkout_worker_budget_exhausted",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            );
        }

        let due = self
            .store()
            .due_checkout_cleanup_compactions(now_ms(), AUTO_COMPACT_CHECKOUT_BATCH_SIZE)?;
        if due.is_empty() {
            let status = if backfill_complete {
                format!("compact_checkout_seeded={scheduled} no_due_candidates")
            } else {
                format!("compact_checkout_seed_progress={scheduled}")
            };
            self.write_artifact_sweep_worker_status(&status)?;
            return Ok(());
        }

        let complete = run_compact_checkout_candidates(
            &due,
            || deadline.saturating_duration_since(Instant::now()),
            |session_id| match self.auto_compact_checkout_candidate(*session_id, deadline) {
                Ok(()) => Ok(()),
                Err(error @ BrokerOpError::Store(_)) => Err(error),
                Err(error) => {
                    self.store().defer_checkout_cleanup_compactions(
                        &[*session_id],
                        now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                        now_ms(),
                    )?;
                    self.write_artifact_sweep_worker_status(&format!(
                        "compact_checkout_candidate_failed session={session_id}: {error}"
                    ))
                }
            },
        )?;
        if !complete {
            self.defer_auto_compact_checkout_worker(
                "compact_checkout_batch_budget_exhausted",
                AUTO_COMPACT_BACKFILL_RETRY_MS,
            )?;
        }
        Ok(())
    }

    /// Rebuild and verify ownership for each candidate; never reuse a prior
    /// checkout's cohort, liveness result, archive proof or lifecycle claim.
    pub(in super::super) fn auto_compact_checkout_candidate(
        &mut self,
        session_id: i64,
        deadline: Instant,
    ) -> Result<(), BrokerOpError> {
        let session = self.store().session(session_id)?;
        if session.origin != crate::SessionOrigin::Spawned
            || !session.status.is_closed()
            || session.cleanup_state != crate::SessionCleanupState::Closed
        {
            self.store().defer_checkout_cleanup_compactions(
                &[session_id],
                now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                now_ms(),
            )?;
            return self.write_artifact_sweep_worker_status("compact_checkout_candidate_changed");
        }
        let worktree = PathBuf::from(&session.worktree_path);
        let cohort = match self.closed_artifact_checkout_cohort_for_session_detailed(
            session_id,
            &worktree,
            Some(deadline),
        )? {
            crate::auto_cleanup::ClosedArtifactCheckoutCohortResolution::Available(cohort) => {
                cohort
            }
            crate::auto_cleanup::ClosedArtifactCheckoutCohortResolution::Unavailable(reason) => {
                self.store().defer_checkout_cleanup_compactions(
                    &[session_id],
                    now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                    now_ms(),
                )?;
                return self.write_artifact_sweep_worker_status(&format!(
                    "compact_checkout_cohort_unavailable session={session_id} reason={}",
                    reason.code()
                ));
            }
        };
        if cohort.owner_session_id() != session_id || cohort.owner_witness().is_none() {
            self.store().defer_checkout_cleanup_compactions(
                &[session_id],
                now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                now_ms(),
            )?;
            return self.write_artifact_sweep_worker_status("compact_checkout_owner_unverified");
        }
        let cleanup_policy = match crate::AutoCleanupPolicy::load(self.main_root()) {
            Ok(policy) => policy,
            Err(reason) => {
                self.store().defer_checkout_cleanup_compactions(
                    &[session_id],
                    now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                    now_ms(),
                )?;
                return self.write_artifact_sweep_worker_status(&format!(
                    "compact_checkout_cleanup_policy_unavailable: {reason}"
                ));
            }
        };
        if !cleanup_policy.auto_remove || cleanup_policy.is_pinned(&worktree) {
            self.store().defer_checkout_cleanup_compactions(
                &[session_id],
                now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                now_ms(),
            )?;
            return self.write_artifact_sweep_worker_status(if cleanup_policy.auto_remove {
                "compact_checkout_pinned_by_cleanup_policy"
            } else {
                "compact_checkout_auto_remove_disabled"
            });
        }

        match self.compact_closed_checkout(&cohort, deadline)? {
            Some(outcome) if outcome.worktree_removed => {
                self.store()
                    .complete_checkout_cleanup_requests_after_removal(
                        &cohort.session_ids(),
                        now_ms(),
                    )?;
                // A removal the shared ownership re-proof authorized says so.
                match cohort.ownership_reproof() {
                    Some(reproof) => self.write_artifact_sweep_worker_status(&format!(
                        "compact_checkout_removed ownership_reproof={reproof}; next due rows remain wakeable"
                    ))?,
                    None => self.write_artifact_sweep_worker_status(
                        "compact_checkout_removed; next due rows remain wakeable",
                    )?,
                }
            }
            Some(_) | None => {
                self.store().defer_checkout_cleanup_compactions(
                    &cohort.session_ids(),
                    now_ms().saturating_add(AUTO_COMPACT_CHECKOUT_RETRY_MS),
                    now_ms(),
                )?;
                self.write_artifact_sweep_worker_status(
                    "compact_checkout_deferred; request retained",
                )?;
            }
        }
        Ok(())
    }
}
