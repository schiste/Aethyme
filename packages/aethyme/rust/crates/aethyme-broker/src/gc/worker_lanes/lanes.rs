//! The lanes of one worker run.

use super::*;

impl Broker {
    pub(in super::super) fn run_artifact_sweep_recovery_worker_lanes(
        &mut self,
    ) -> Result<(), BrokerOpError> {
        // The worker's removal and retirement lanes share one worktree
        // listing for the lookups that re-verify on disk.
        let _inventory = crate::git::WorktreeInventoryRunScope::enter();
        let gates_open_for_test = worker_lane_gates_open_for_test();
        if !gates_open_for_test
            && !matches!(std::env::var(ARTIFACT_SWEEP_WORKER_ENV).as_deref(), Ok("1"))
        {
            self.write_artifact_sweep_worker_status("refused_environment")?;
            return Ok(());
        }
        if !gates_open_for_test && crate::host_state::path_is_ephemeral(self.main_root()) {
            self.write_artifact_sweep_worker_status("refused_ephemeral_repository")?;
            return Ok(());
        }
        self.reconcile_checkout_cleanup_outbox()?;
        self.reconcile_compact_checkout_backfill()?;
        let reconciled_terminal_rows =
            self.reconcile_terminal_checkout_cleanup_requests(now_ms())?;
        if reconciled_terminal_rows > 0 {
            self.write_artifact_sweep_worker_status(&format!(
                "terminal_checkout_requests_reconciled={reconciled_terminal_rows}"
            ))?;
        }
        // Retiring closed checkouts and draining their trash needs no other
        // lane to be due: it runs first in every worker run that finds it
        // due, within its own budget, and never waits for memory pressure.
        if self.checkout_retirement_due(now_ms()) && artifact_worker_post_boot_hold_now().is_none()
        {
            crate::warn_unrecorded(
                "retire closed checkouts and drain their trash",
                self.run_checkout_retirement(Instant::now() + CHECKOUT_RETIREMENT_WORKER_BUDGET)
                    .map(|_| ()),
            );
        }
        // The main-checkout sync timer: one bounded fetch and one
        // fast-forward attempt when a launcher claimed the slot.
        let main_root = self.main_root().to_path_buf();
        crate::main_checkout_sync::run_timer_lane(self.store(), &main_root, now_ms());
        // The import map of the default branch, after the fetch above may
        // have moved it. A repository without the PR-watch service has no
        // other regular trigger.
        crate::main_graph::request_build(&main_root);
        // Local branches of cleaned sessions whose work is merged: one
        // bounded slice per run.
        self.run_merged_branch_lane();
        // Git litter that slows every ref listing: remote-tracking refs of
        // branches deleted on the remote. Gated per rule, bounded per pass.
        self.run_ref_backlog_lane();
        // Closed checkouts that still exist and have no snapshot ref: a few per run.
        self.run_snapshot_backfill_lane();
        // Git's rerere cache, which Git itself prunes only in `git gc`: once an hour.
        self.run_rerere_cache_lane();
        // JJ workspaces whose checkout directory is gone: bounded batches,
        // every 15 minutes while there is work, every 6 hours otherwise.
        self.run_jj_orphan_workspace_lane();
        // Git worktree registrations whose folder is gone: proven dead one
        // by one, at most every hour while there is work.
        self.run_dead_worktree_registration_lane();
        // JJ's operation history, which JJ never trims: keep the newest
        // operations, delete unreachable op-store files. Rare and paced.
        self.run_jj_op_history_lane();
        // Gate logs older than 24 h that no gate result row names: once an hour.
        self.run_gate_log_retention_lane();
        // Aged gate result rows of closed sessions and their logs: once an hour.
        self.run_gate_row_expiry_lane();
        // Old observational events, finished operations and receipts, and the
        // caches of closed sessions: short batches, once an hour when done.
        self.run_record_retention_lane();
        // Lock files of cleaned sessions and old review logs: once an hour.
        self.run_session_run_files_lane();
        // Artifact-use locks and markers left behind by retired or removed
        // checkouts and killed producers: once an hour, capped per run.
        self.run_artifact_use_reconcile_lane();
        let artifact_pending = self.artifact_sweep_backlog_pending()?
            && crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root());
        let checkout_cleanup_pending = self.auto_checkout_cleanup_recovery_requested()?;
        let session_retirement_state = self.session_retirement_recovery_state()?;
        let mut session_retirement_pending = session_retirement_state.unwrap_or(false);
        let compact_pending = self.compact_checkout_work_pending()?;
        let removal_trigger = self.checkout_removal_trigger_due(now_ms())?;
        let capacity_removal_due = removal_trigger.is_some();
        let steady_removal_due = removal_trigger == Some(CheckoutRemovalTrigger::Steady);
        if !(artifact_pending
            || checkout_cleanup_pending
            || session_retirement_pending
            || compact_pending
            || capacity_removal_due)
        {
            if session_retirement_state.is_some() {
                self.write_artifact_sweep_worker_status("no_backlog")?;
            }
            return Ok(());
        }
        // Retirement gets its share of every worker run, not only of runs a
        // foreground pass happened to leave a request for: a run started for
        // any lane queues one itself (outside the ten-minute pause after a
        // completed lap).
        if !session_retirement_pending {
            self.request_worker_session_retirement();
            session_retirement_pending = self.session_retirement_recovery_requested()?;
        }
        let namespace = self.artifact_sweep_namespace()?.to_string();
        let now = now_ms();
        let artifact_due = artifact_pending
            && !worker_retry_pending(self.store(), &namespace, now)?
            && !self.artifact_sweep_worker_resting(now)?;
        let checkout_cleanup_due =
            checkout_cleanup_pending && !self.auto_checkout_cleanup_retry_pending(now)?;
        let session_retirement_generation = if session_retirement_pending {
            self.session_retirement_due_generation(now)?
        } else {
            None
        };
        let session_retirement_due = session_retirement_generation.is_some();
        let compact_due = compact_pending && self.compact_checkout_work_due(now)?;
        if !(artifact_due
            || checkout_cleanup_due
            || session_retirement_due
            || compact_due
            || capacity_removal_due)
        {
            self.write_artifact_sweep_worker_status("retry_deferred")?;
            return Ok(());
        }
        if !gates_open_for_test && !artifact_worker_runtime_is_aligned() {
            if steady_removal_due {
                self.defer_steady_removal(ARTIFACT_WORKER_STEADY_IDLE_RETRY_MS)?;
            }
            if artifact_due {
                self.defer_artifact_sweep_worker("runtime_pair_unverified")?;
            }
            if checkout_cleanup_due {
                self.defer_auto_checkout_cleanup_worker("runtime_pair_unverified")?;
            }
            if session_retirement_due {
                self.defer_session_retirement_worker("session_retirement_runtime_pair_unverified")?;
            }
            if compact_due {
                self.defer_auto_compact_checkout_worker(
                    "compact_checkout_runtime_pair_unverified",
                    AUTO_COMPACT_BACKFILL_RETRY_MS,
                )?;
            }
            return Ok(());
        }
        // Right after boot the machine is busy starting everything else: the
        // heavy lanes (checkout removal, compaction and its cohort-index
        // walk, requested checkout cleanup) are not due yet. Their requests
        // stay durable and become due when the hold ends.
        let heavy_lanes_held = match artifact_worker_post_boot_hold_now() {
            Some(remaining) if capacity_removal_due || compact_due || checkout_cleanup_due => {
                self.hold_heavy_artifact_worker_lanes_after_boot(
                    remaining,
                    removal_trigger,
                    compact_due,
                    checkout_cleanup_due,
                )?;
                true
            }
            _ => false,
        };
        let capacity_removal_due = capacity_removal_due && !heavy_lanes_held;
        let compact_due = compact_due && !heavy_lanes_held;
        let checkout_cleanup_due = checkout_cleanup_due && !heavy_lanes_held;
        if heavy_lanes_held && !(artifact_due || session_retirement_due) {
            return Ok(());
        }
        let coalesced = self.take_coalesced_artifact_worker_requests()?;
        unattended_pacing::record_requests_coalesced(coalesced);
        // One unattended deleter per machine: the pacer takes the host
        // deleter slot right before each deletion and gives it back after
        // it, so the run starts judging at once instead of queueing behind
        // another repository's whole run.
        let worker_started = Instant::now();
        // Leaked Git probe directories. Each goes through the pinned tree
        // removal, so it is paced and takes the host deleter slot (with its
        // pressure check) only while it deletes; the fresh Git verdict check
        // runs when the removal opens the tree, before any pacer gate. A slot
        // busy for one directory ends the sweep's waiting for the others;
        // the cache lane starts with a fresh pass either way.
        {
            let _span = crate::phase_telemetry::span("artifact_worker_probe_directory_sweep");
            crate::git_probe_cache::sweep_stale_probe_directories();
        }
        unattended_pacing::clear_host_deleter_busy();
        // Removal is what frees a checkout slot: it goes first, before
        // retirement and cache work, under capacity pressure with the
        // capacity limits and otherwise as the steady removal of landed
        // checkouts (a shorter slice, fewer removals, longer waits). Across
        // the run's slices it may use all of the cache lane but
        // `ARTIFACT_WORKER_CACHE_LANE_MIN`, so the cache lane always keeps
        // that much of the run.
        let cache_lane_reserved = if artifact_due {
            ARTIFACT_WORKER_CACHE_LANE_MIN
        } else {
            Duration::ZERO
        };
        let capacity_allowance = capacity_allowance_per_run(artifact_due.then(|| {
            artifact_worker_cache_lane_duration(
                checkout_cleanup_due,
                compact_due,
                session_retirement_due,
            )
        }));
        let capacity_spent = std::cell::Cell::new(Duration::ZERO);
        let capacity_limits = || CapacitySliceLimits {
            budget: ARTIFACT_WORKER_CAPACITY_REMOVAL_SLICE
                .min(capacity_allowance.saturating_sub(capacity_spent.get())),
            cache_lane_reserved,
            ..CapacitySliceLimits::WORKER
        };
        let capacity_slice_started = Instant::now();
        if capacity_removal_due {
            // Steady removal keeps taking slices while its lap is unfinished
            // and nothing blocks, within the capacity allowance of the run.
            self.run_capacity_removal_slices(
                worker_started,
                capacity_allowance,
                capacity_limits(),
            )?;
        }
        let capacity_slice_used = capacity_slice_started.elapsed();
        capacity_spent.set(capacity_slice_used);
        if let Some(request_generation) = session_retirement_generation {
            self.run_worker_retirement_share(request_generation, worker_started)?;
        } else {
            crate::phase_telemetry::add("artifact_worker_retirement_not_due", Duration::ZERO);
        }
        let cache_lane_result = if artifact_due {
            (|| {
                let policy = load_retention_policy(self.main_root())?;
                if policy.artifact_sweep_budget_ms == 0 {
                    return self.defer_artifact_sweep_worker("artifact_sweep_disabled");
                }
                let request_generation = self
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or(0);
                // Cache discovery/removal shares the singleton process with a
                // separate cleanup lane. It yields a reserved tranche whenever
                // any due lifecycle lane needs time, so a wide cache backlog
                // cannot starve retirement or checkout progress.
                let cache_duration = artifact_worker_cache_lane_duration(
                    checkout_cleanup_due,
                    compact_due,
                    session_retirement_due,
                )
                .saturating_sub(capacity_slice_used);
                let mut cache_passes = 0usize;
                self.run_artifact_sweep_recovery_worker_loop(
                    &policy,
                    request_generation,
                    Some(ARTIFACT_SWEEP_WORKER_MAX_PASSES),
                    Some(cache_duration),
                    |broker, policy, remaining| {
                        let mut remaining = remaining;
                        if cache_passes > 0 {
                            // Each pass releases the GC lock; leave it free
                            // long enough for a waiter, then let checkout
                            // removal take its slice before more cache work
                            // (unless the post-boot hold put removal off).
                            let started = Instant::now();
                            std::thread::sleep(ARTIFACT_WORKER_GC_LOCK_YIELD);
                            if !heavy_lanes_held {
                                broker.run_capacity_removal_slice_isolated(
                                    worker_started,
                                    capacity_limits(),
                                    false,
                                )?;
                            }
                            let used = started.elapsed();
                            capacity_spent.set(capacity_spent.get().saturating_add(used));
                            remaining = remaining.map(|remaining| remaining.saturating_sub(used));
                            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                                return Ok((ArtifactSweepOutcome::no_work(false, None), 0));
                            }
                        }
                        // A cache pass takes the GC lock too: let a waiting
                        // foreground command have it first.
                        let waited = wait_out_foreground_gc_lock_waiter(
                            broker.main_root(),
                            remaining
                                .unwrap_or(GC_LOCK_FOREGROUND_WAIT)
                                .min(GC_LOCK_FOREGROUND_WAIT),
                            "artifact_worker_cache_yielded_to_foreground",
                        );
                        remaining = remaining.map(|remaining| remaining.saturating_sub(waited));
                        if remaining.is_some_and(|remaining| remaining.is_zero()) {
                            return Ok((ArtifactSweepOutcome::no_work(false, None), 0));
                        }
                        cache_passes += 1;
                        crate::phase_telemetry::add("artifact_worker_cache_passes", Duration::ZERO);
                        let deadline =
                            Instant::now() + artifact_worker_cache_pass_budget(remaining);
                        unattended_pacing::clear_host_deleter_busy();
                        let pass = {
                            let _span = crate::phase_telemetry::span("artifact_worker_cache_pass");
                            broker.sweep_artifacts_autonomously_with_deadline(
                                policy,
                                ArtifactSweepScope::AutomaticContinuation,
                                Some(deadline),
                            )
                        };
                        if pass
                            .as_ref()
                            .is_ok_and(|(outcome, _)| outcome.entries_reclaimed == 0)
                        {
                            crate::phase_telemetry::add(
                                "artifact_worker_cache_pass_reclaimed_nothing",
                                Duration::ZERO,
                            );
                        }
                        // Each tree removal gives the deleter slot back when
                        // it returns; nothing of this pass keeps it into the
                        // next one's discovery.
                        unattended_pacing::release_host_deleter_slot();
                        pass
                    },
                )
            })()
        } else {
            Ok(())
        };

        self.run_cleanup_after_cache_lane(cache_lane_result, |broker| {
            // Compact archives run only in this detached worker. A fresh
            // wake may have arrived during the cache lane, so recheck policy,
            // the backfill marker and per-session due times here.
            let compact_pending = !heavy_lanes_held && broker.compact_checkout_work_pending()?;
            let compact_due = compact_pending && broker.compact_checkout_work_due(now_ms())?;
            let cleanup_pending_before_compact = if compact_due {
                broker.auto_checkout_cleanup_recovery_requested()?
            } else {
                false
            };
            let cleanup_due_before_compact = cleanup_pending_before_compact
                && !broker.auto_checkout_cleanup_retry_pending(now_ms())?;
            if compact_due {
                let remaining_for_compact = || {
                    ARTIFACT_SWEEP_WORKER_MAX_DURATION
                        .saturating_sub(worker_started.elapsed())
                        .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)
                };
                let cleanup_reserve = if cleanup_due_before_compact {
                    AUTO_CHECKOUT_CLEANUP_WORKER_RESERVE
                } else {
                    Duration::ZERO
                };
                let _span = crate::phase_telemetry::span("artifact_worker_compact_checkout_pass");
                // The index walk paces itself and holds no lock: it runs
                // first, on its own budget within the worker's, before the
                // pin and the GC lock, so its waits block no one and the
                // pass keeps its full budget.
                match broker.compact_checkout_index_catch_up(
                    remaining_for_compact().saturating_sub(cleanup_reserve),
                ) {
                    Err(error @ BrokerOpError::Store(_)) => return Err(error),
                    Err(error) => broker.defer_auto_compact_checkout_worker(
                        &format!("compact_checkout_index_failed: {error}"),
                        AUTO_COMPACT_CHECKOUT_RETRY_MS,
                    )?,
                    Ok(()) => {
                        if let Some(pass_budget) = compact_checkout_worker_pass_budget(
                            remaining_for_compact(),
                            cleanup_due_before_compact,
                        ) {
                            let deadline = Instant::now() + pass_budget;
                            let pass = broker.with_host_deleter_pin(|broker| {
                                Ok(broker.auto_compact_checkout_recovery_pass_indexed(deadline))
                            })?;
                            match pass {
                                None => broker.defer_auto_compact_checkout_worker(
                                    "compact_checkout_host_deleter_busy",
                                    ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
                                )?,
                                Some(Err(error)) => {
                                    if matches!(error, BrokerOpError::Store(_)) {
                                        return Err(error);
                                    }
                                    broker.defer_auto_compact_checkout_worker(
                                        &format!("compact_checkout_pass_failed: {error}"),
                                        AUTO_COMPACT_CHECKOUT_RETRY_MS,
                                    )?;
                                }
                                Some(Ok(_)) => {}
                            }
                        } else {
                            broker.defer_auto_compact_checkout_worker(
                                "compact_checkout_worker_reserve_unavailable",
                                AUTO_COMPACT_BACKFILL_RETRY_MS,
                            )?;
                        }
                    }
                }
            }

            // A cleanup request may have arrived while the cache lane was
            // working. Re-read its generation instead of letting the worker
            // exit with newly queued work stranded behind its singleton lock.
            // A close that found this worker holding the GC lock left its
            // request in the outbox without a generation: queue it first.
            broker.reconcile_checkout_cleanup_outbox()?;
            let cleanup_pending = broker.auto_checkout_cleanup_recovery_requested()?;
            let cleanup_due = !heavy_lanes_held
                && cleanup_pending
                && !broker.auto_checkout_cleanup_retry_pending(now_ms())?;
            if cleanup_due {
                let request_generation = broker
                    .artifact_sweep_meta_get(AUTO_CHECKOUT_CLEANUP_REQUESTED_KEY)?
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or(0);
                let remaining =
                    ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(worker_started.elapsed());
                let ran = broker.with_host_deleter_pin(|broker| {
                    broker.run_auto_checkout_cleanup_recovery_worker_loop(
                        request_generation,
                        Some(AUTO_CHECKOUT_CLEANUP_WORKER_MAX_PASSES),
                        Some(remaining.saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)),
                        |broker, generation, pass_budget| {
                            let Some(pass_budget) = pass_budget else {
                                return Ok(None);
                            };
                            let deadline = Instant::now() + pass_budget;
                            broker.auto_checkout_cleanup_recovery_pass(generation, deadline)
                        },
                    )
                })?;
                if ran.is_none() {
                    broker.defer_auto_checkout_cleanup_worker_for(
                        "checkout_cleanup_host_deleter_busy",
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS,
                    )?;
                }
            }

            // A request may arrive while this process owns the singleton
            // worker lock and is spending its cache, compaction, or checkout
            // tranche. Re-read it last and use only the reserved time left
            // under the original five-minute worker cap.
            if let Some(request_generation) = broker.session_retirement_due_generation(now_ms())? {
                let remaining =
                    ARTIFACT_SWEEP_WORKER_MAX_DURATION.saturating_sub(worker_started.elapsed());
                if remaining.is_zero() {
                    broker.defer_session_retirement_request(
                        request_generation,
                        "session_retirement_post_cache_reserve_unavailable",
                    )?;
                    broker.write_artifact_sweep_worker_status(
                        "session_retirement_post_cache_reserve_unavailable",
                    )?;
                } else {
                    let started = Instant::now();
                    broker.run_session_retirement_recovery_worker_loop_isolated(
                        request_generation,
                        Some(SESSION_RETIREMENT_WORKER_MAX_PASSES),
                        Some(remaining.min(SESSION_RETIREMENT_WORKER_RUN_BUDGET)),
                    )?;
                    crate::phase_telemetry::add(
                        "artifact_worker_retirement_share_used",
                        started.elapsed(),
                    );
                }
            }
            Ok(())
        })?;
        // How long this run held the host's single-deleter slot is the
        // pacer's `host_slot_held_ms`, recorded with the run's summary as
        // `artifact_worker_host_slot_held`.
        Ok(())
    }
}
