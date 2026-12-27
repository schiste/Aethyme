//! One run of the retirement lane.

use super::*;

impl Broker {
    /// The worker lane: judge closed sessions that still have a checkout,
    /// by session-id cursor, until `deadline` less the drain's share (two
    /// thirds of the time, half while the trash is behind), then drain the
    /// trash with at least its share ([`trash_drain_deadline`]).
    pub(crate) fn run_checkout_retirement(
        &mut self,
        deadline: Instant,
    ) -> Result<CheckoutRetirementReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("checkout_retirement_run");
        let _lane = RetirementLaneScope::enter();
        // One `git worktree list` for the whole run, not one per checkout.
        let _inventory = crate::git::WorktreeInventoryRunScope::enter();
        let started = Instant::now();
        let window = deadline.saturating_duration_since(started);
        let setup_span = crate::phase_telemetry::span("checkout_retirement_setup");
        let trash_behind = self
            .checkout_trash_deletable_backlog(&self.checkout_trash_rows())
            .behind(crate::clock::epoch_ms());
        let sweep_deadline = retirement_sweep_deadline(started, window, trash_behind);
        let mut report = CheckoutRetirementReport::default();
        // Closed checkouts still on disk, as the last strip pass counted
        // them: a large backlog gets the closed lap a larger floor, and the
        // lap before the strip passes.
        let closed_backlog = self
            .checkout_retirement_progress()
            .strip
            .backlog
            .closed_folders;
        drop(setup_span);
        let closed_floor = closed_lap_floor(closed_backlog);
        report.closed_lap_first = closed_lap_first(closed_backlog);
        // Resolving the open sessions' paths may use the window less the
        // closed lap's floor (never less than a third of it).
        let open_paths_started = Instant::now();
        let begun = self
            .begin_checkout_retirement_run(started + open_paths_allowance(window, closed_floor))?;
        report.open_paths_ms =
            u64::try_from(open_paths_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some(mut run) = begun {
            report.open_path_resolutions = 1;
            report.open_sessions = run.open_paths.len();
            #[cfg(test)]
            AFTER_OPEN_PATHS.with(|hook| {
                if let Some(hook) = hook.borrow_mut().as_mut() {
                    hook();
                }
            });
            // Each phase gets a share of what is left of the sweep window,
            // never less than its floor (within the lane's own deadline), so
            // a slow phase before it cannot leave it nothing: on the busiest
            // repository 0.8.122's laps got 14 ms and 4 ms after the open
            // paths and the strip pass used the window.
            let share = |part: u32, of: u32, floor: std::time::Duration| {
                let left = sweep_deadline.saturating_duration_since(Instant::now());
                (Instant::now() + (left * part / of).max(floor)).min(deadline)
            };
            // Strip regenerable directories out of closed checkouts: O(1)
            // renames, no walk, capped per run, so the judgement laps that
            // follow see small trees; then the idle open sessions' ones,
            // each pass with its own share.
            let strip_passes =
                |this: &mut Self, run: &mut RetireRun, report: &mut CheckoutRetirementReport| {
                    let strip_deadline = share(2, 5, RETIRE_STRIP_MIN_SHARE);
                    run.deadline = strip_deadline;
                    report.strip = this.strip_closed_checkouts(
                        run,
                        strip_deadline,
                        super::super::strip::STRIP_CHECKOUTS_PER_RUN,
                    );
                    let idle_backlog: usize =
                        this.meta_json(super::super::strip_idle::IDLE_STRIP_BACKLOG_KEY);
                    let idle_floor = if idle_backlog >= RETIRE_IDLE_STRIP_BACKLOG_AT {
                        crate::phase_telemetry::add(
                            "checkout_idle_strip_backlog_floor",
                            std::time::Duration::ZERO,
                        );
                        RETIRE_IDLE_STRIP_BACKLOG_MIN_SHARE
                    } else {
                        RETIRE_IDLE_STRIP_MIN_SHARE
                    };
                    let idle_deadline = share(1, 4, idle_floor);
                    run.deadline = idle_deadline;
                    report.idle_strip = this.strip_idle_open_checkouts(
                        run,
                        idle_deadline,
                        super::super::strip_idle::IDLE_STRIP_CHECKOUTS_PER_RUN,
                    );
                    // Then park the checkouts of stale sessions whose work is
                    // on the remote: the idle strip already took what it may,
                    // the rest of a checkout is rebuilt from its pushed branch.
                    let park_deadline = share(1, 6, RETIRE_PARK_MIN_SHARE);
                    run.deadline = park_deadline;
                    report.park = this.park_stale_checkouts(
                        run,
                        park_deadline,
                        super::super::park::PARKS_PER_PASS,
                    );
                };
            if !report.closed_lap_first {
                strip_passes(self, &mut run, &mut report);
            }
            // Session scratch directories of closed (or replaced) sessions,
            // and the finished command runs of open ones: O(1) renames into
            // the trash with a small fixed budget, before the laps, so build
            // output left there never waits behind them. The run's
            // open-file observation, when this pass is the first to need it,
            // keeps its full budget outside that one: the later laps reuse
            // it. Neither is cut short by what the phases before used of the
            // lane's window (a floor, as for the other phases), but neither
            // starts new work later than `SCRATCH_OVERRUN_MAX` past the
            // lane's deadline: with one item in flight (a replaced
            // directory's fresh observation, 10 s, and a rename) the run
            // ends at most that plus 10 s plus one move past it.
            let scratch_latest = deadline + super::super::scratch::SCRATCH_OVERRUN_MAX;
            run.deadline = (Instant::now()
                + RETIRE_PROCESS_USE_BUDGET
                + super::super::scratch::SCRATCH_RETIRE_BUDGET)
                .min(scratch_latest);
            report.scratch = self.retire_session_scratch(
                &mut run,
                super::super::scratch::SCRATCH_RETIRE_BUDGET,
                scratch_latest,
            );
            // Closed sessions first, then the leftover folders of sessions
            // already recorded as cleaned, each lap with its own cursor and
            // its own share so neither starves the other. Before the strip
            // passes, the closed lap has the rest of the sweep window (at
            // least its floor); after them, half of what they left.
            if closed_floor > RETIRE_LAP_MIN_SHARE {
                crate::phase_telemetry::add(
                    "checkout_retirement_closed_lap_backlog_floor",
                    std::time::Duration::ZERO,
                );
            }
            let closed_deadline = if report.closed_lap_first {
                crate::phase_telemetry::add(
                    "checkout_retirement_closed_lap_first",
                    std::time::Duration::ZERO,
                );
                share(1, 1, closed_floor)
            } else {
                share(1, 2, closed_floor)
            };
            // The closed and cleaned laps run under this repository's
            // retirement lane lock, the one the lane process holds for its
            // whole life: the kernel lock makes the worker's laps and the
            // lane process exclusive, so a checkout is never judged by both
            // and the lap cursors have one writer. When the lane holds it,
            // both laps are the lane's this run.
            let lap_lock = crate::host_state::resolve_host_state_dir().map(|(host_dir, _)| {
                crate::checkout_trash::try_catchup_lane_lock(
                    &self.checkout_retirement_lane_lock_path(&host_dir),
                    self.main_root(),
                )
            });
            let lane_process_live = matches!(lap_lock, Some(Ok(None)));
            if lane_process_live {
                crate::phase_telemetry::add(
                    "checkout_retirement_laps_left_to_lane_process",
                    std::time::Duration::ZERO,
                );
                report.closed_stop = "not_reached_lane_process";
            } else {
                run.deadline = closed_deadline;
                report.lap_complete =
                    self.retirement_lap(&mut run, &mut report, false, closed_deadline)?;
            }
            if report.closed_lap_first {
                strip_passes(self, &mut run, &mut report);
            }
            if !report.process_use_unavailable && !lane_process_live {
                let cleaned_deadline = share(1, 1, RETIRE_CLEANED_LAP_MIN_SHARE);
                run.deadline = cleaned_deadline;
                report.cleaned_lap_complete =
                    self.retirement_lap(&mut run, &mut report, true, cleaned_deadline)?;
            }
            drop(lap_lock);
        } else {
            crate::phase_telemetry::add(
                "checkout_retirement_open_paths_unresolved",
                std::time::Duration::ZERO,
            );
            report.closed_stop = "not_reached_open_paths";
        }
        // The per-repository bound on archive bytes (both locations),
        // recorded in the storage ledger by location. It runs before the
        // drain, which may use the rest of the lane, with at least its own
        // small reserve; it bounds itself further inside. While the last
        // pass knew the size of every archive (measured then or earlier) and
        // found them within the bound, and this run's laps (which ran above)
        // wrote no archive, it runs at most every
        // `RETIRE_ARCHIVE_BOUND_INTERVAL_MS`.
        let last_archive_bound = self.last_recovery_archive_bound();
        if archive_bound_due(last_archive_bound, crate::clock::epoch_ms()) {
            let _span = crate::phase_telemetry::span("checkout_retirement_archive_bound");
            self.record_recovery_archive_bound(
                deadline.max(Instant::now() + RETIRE_ARCHIVE_BOUND_RESERVE),
            );
        } else {
            crate::phase_telemetry::add(
                "checkout_retirement_archive_bound_not_due",
                std::time::Duration::ZERO,
            );
            if last_archive_bound.is_some_and(|last| last.partial) {
                crate::phase_telemetry::add(
                    "checkout_retirement_archive_bound_not_due_partial",
                    std::time::Duration::ZERO,
                );
            }
        }
        let drain_deadline = trash_drain_deadline(deadline, Instant::now(), window, trash_behind);
        if drain_deadline > deadline && !self.checkout_trash_rows().is_empty() {
            crate::phase_telemetry::value(
                "checkout_trash_drain_budget_extended",
                drain_deadline.saturating_duration_since(deadline),
            );
        }
        let host_dir = self.storage_context().host_state_dir.as_deref();
        report.trash = self.retirement_trash_drain(host_dir, drain_deadline);
        self.record_session_scratch_usage(report.trash.scratch_bytes);
        // Reclaim-plan review snapshots pile up at the pool root unless a
        // plan runs to sweep them (1,215 on the busiest repository): the
        // worker sweeps the stale ones too, with the writer's bounds.
        if let Ok(root) =
            self.require_bound_repository_worktree_root("reclaim plan snapshot pruning")
        {
            let _span = crate::phase_telemetry::span("checkout_retirement_prune_reclaim_snapshots");
            let removed = crate::reclaim::prune_review_snapshots(
                &root,
                std::time::SystemTime::now(),
                Instant::now() + crate::reclaim::SNAPSHOT_PRUNE_BUDGET,
                crate::reclaim::SNAPSHOT_PRUNE_MAX,
                None,
            );
            if removed > 0 {
                crate::phase_telemetry::add(
                    "reclaim_snapshots_pruned_by_worker",
                    std::time::Duration::ZERO,
                );
                crate::phase_telemetry::attach(
                    "reclaim_snapshots_pruned_by_worker",
                    serde_json::json!(removed),
                );
            }
        }
        self.reap_idle_lane_locks_if_due(host_dir);
        // The command metrics log otherwise grows until a reviewed GC runs
        // (about 500 MB on the busiest repository): trim it to retention, at
        // most daily, within this run's deadline.
        self.trim_command_metrics_log_if_due(deadline);
        // The standing rule: no build cache older than a day. The host-wide
        // environment cache has no other unattended eviction.
        if let Some(host_state) = self.storage_context().host_state_dir.as_deref() {
            crate::environments::cache::prune_idle_builds_if_due(
                host_state,
                crate::clock::epoch_ms(),
                deadline,
            );
        }
        // Expiring pins is not urgent (a pin only keeps a commit longer)
        // and used its whole budget on every run: it runs at most every
        // `RETIRE_PIN_PRUNE_INTERVAL_MS`, so the runs in between end sooner
        // and the next run, with its laps, starts sooner.
        let retired_pins = if retire_pin_prune_due(
            self.store_ref()
                .meta_get(CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY)
                .ok()
                .flatten()
                .and_then(|value| value.parse().ok()),
            crate::clock::epoch_ms(),
        ) {
            let _prune_span = crate::phase_telemetry::span("checkout_retirement_prune_pins");
            crate::warn_unrecorded(
                "record when retired-commit pins were expired",
                self.store_ref().meta_set(
                    CHECKOUT_RETIREMENT_PINS_PRUNED_AT_KEY,
                    &crate::clock::epoch_ms().to_string(),
                ),
            );
            match self.prune_retired_pins_until(Some(Instant::now() + RETIRE_PIN_PRUNE_BUDGET)) {
                Ok(remaining) => remaining,
                Err(error) => {
                    crate::warn_unrecorded::<(), _>("expire retired-commit pins", Err(error));
                    self.checkout_retirement_progress().retired_pins
                }
            }
        } else {
            crate::phase_telemetry::add(
                "checkout_retirement_prune_pins_not_due",
                std::time::Duration::ZERO,
            );
            self.checkout_retirement_progress().retired_pins
        };
        let _record_span = crate::phase_telemetry::span("checkout_retirement_record_progress");
        let kept = report.kept.values().sum::<usize>();
        crate::phase_telemetry::attach(
            "checkout_retirement",
            serde_json::json!({
                "examined": report.examined,
                "closed_examined": report.closed_examined,
                "closed_stop": report.closed_stop,
                "closed_lap_first": report.closed_lap_first,
                "open_sessions": report.open_sessions,
                "open_paths_ms": report.open_paths_ms,
                "retired_clean": report.retired_clean,
                "retired_forced": report.retired_forced,
                "retired_cleaned_leftovers": report.retired_cleaned_leftovers,
                "kept": report.kept,
                "adopted": report.adopted,
                "trash_entries_removed": report.trash.entries_removed,
                "closed_backlog": closed_backlog,
                "closed_lap_floor_ms": u64::try_from(closed_lap_floor(closed_backlog).as_millis())
                    .unwrap_or(u64::MAX),
                "elapsed_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            }),
        );
        let previous = self.checkout_retirement_progress();
        let shrinking = report.retired_clean + report.retired_forced > 0
                || report.strip.directories_stripped > 0
                || report.idle_strip.strip.directories_stripped > 0
                || report.park.parked > 0
                || report.scratch.retired > 0
                || report.trash.entries_removed > 0
                // A live catch-up lane drains the trash meanwhile.
                || report.trash.skipped_for_catchup_lane
                || (report.trash.entries_pending == 0 && kept == 0);
        let progress = CheckoutRetirementProgress {
            trash_pending: report.trash.entries_pending,
            kept,
            stalled_runs: if shrinking {
                0
            } else {
                previous.stalled_runs.saturating_add(1)
            },
            reported_trash_entries: report.trash.reported.clone(),
            unrecognized_trash_entries: report.trash.unrecognized_names.clone(),
            retired_pins,
            stale_pending_trash_entries: report.trash.stale_pending.clone(),
            process_use_unavailable: report.process_use_unavailable
                || report.trash.process_use_unknown,
            trash_entries_in_use: report.trash.entries_in_use,
            trash_in_use_entries: report.trash.in_use_names.clone(),
            trash_oldest_entry_ms: report.trash.oldest_pending_created_ms,
            trash_growing_runs: next_trash_growing_runs(
                previous.trash_growing_runs,
                previous.trash_pending,
                report.trash.entries_pending,
            ),
            strip: self.next_checkout_strip_progress(&previous.strip, &report),
        };
        if progress.strip.backlog.observed_at_ms > 0
            && let Some(host_state) = self.storage_context().host_state_dir.as_deref()
        {
            let backlog = &progress.strip.backlog;
            // The lane process retires most checkouts and counts its own.
            let days = self.days_with_lane_retirements(progress.strip.days.clone());
            let today = days.last_key_value();
            let byte_estimate: super::super::strip_idle::CheckoutByteEstimate =
                self.meta_json(super::super::strip_idle::IDLE_STRIP_ESTIMATE_KEY);
            crate::warn_unrecorded(
                "record checkout counts in the storage ledger",
                crate::storage_ledger::record_checkout_counts(
                    host_state,
                    &self.main_root().to_string_lossy(),
                    crate::storage_ledger::CheckoutCounts {
                        folders: backlog.folders,
                        closed_folders: backlog.closed_folders,
                        closed_with_regenerable: backlog.closed_with_regenerable,
                        bytes_freed_by_strip: progress.strip.bytes_freed_total,
                        last_checkouts_stripped: progress.strip.last_checkouts_stripped,
                        last_directories_stripped: progress.strip.last_directories_stripped,
                        observed_at_ms: backlog.observed_at_ms,
                        worktree_root: byte_estimate.worktree_root,
                        open_checkouts: byte_estimate.open_checkouts,
                        sampled_checkouts: byte_estimate.sampled,
                        measured_checkout_bytes: byte_estimate.measured_bytes,
                        estimated_checkout_bytes: byte_estimate.estimated_bytes,
                        sessions_created_today: today.map_or(0, |(_, day)| day.sessions_created),
                        checkouts_retired_today: today.map_or(0, |(_, day)| day.checkouts_retired),
                        today: today.map(|(number, _)| *number),
                    },
                ),
            );
        }
        crate::warn_unrecorded(
            "record checkout retirement progress",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_PROGRESS_KEY,
                &serde_json::to_string(&progress).unwrap_or_default(),
            ),
        );
        let busy = retirement_run_busy(&report);
        if !busy && retirement_run_busy_ignoring_lane_ownership(&report) {
            // The run would have been rescheduled in a minute only because
            // the live lane process owns the laps.
            crate::phase_telemetry::add(
                "checkout_retirement_next_run_lane_owned",
                std::time::Duration::ZERO,
            );
        }
        let next = crate::clock::epoch_ms().saturating_add(if busy {
            RETIRE_BUSY_RECHECK_MS
        } else {
            RETIRE_IDLE_RECHECK_MS
        });
        crate::warn_unrecorded(
            "schedule the next checkout retirement run",
            self.store_ref()
                .meta_set(CHECKOUT_RETIREMENT_DUE_KEY, &next.to_string()),
        );
        Ok(report)
    }
}
