//! One removal slice.

use super::*;

impl Broker {
    /// [`Self::run_capacity_removal_slice_with`], also returning what the
    /// worker needs to decide whether to take another slice right away
    /// (`None` when no slice ran). A `continuation` slice follows one of
    /// the same run that stopped with the steady lap unfinished: it skips
    /// the steady retry that slice set, but not a hard retry, and is due
    /// only while a closed spawned session still holds its checkout.
    pub(in super::super) fn run_capacity_removal_slice_inner(
        &mut self,
        worker_started: Instant,
        limits: CapacitySliceLimits,
        continuation: bool,
    ) -> Result<CapacitySliceRun, BrokerOpError> {
        let slice_end = |worker_started: Instant| {
            ARTIFACT_SWEEP_WORKER_MAX_DURATION
                .saturating_sub(worker_started.elapsed())
                .saturating_sub(SESSION_RETIREMENT_WORKER_RESERVE)
        };
        let started = Instant::now();
        let mut budget = slice_end(worker_started).min(limits.budget);
        let now = now_ms();
        if !crate::AutoCleanupPolicy::load(self.main_root()).is_ok_and(|policy| policy.auto_remove)
        {
            return Ok((None, None));
        }
        let recorded_pressure = self.recorded_checkout_capacity_pressure_at_current_limit();
        let pressure_retry_pending =
            self.removal_retry_pending(ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY, now)?;
        // Before counting: under recorded pressure only the pressure retry
        // gates the slice, as it always did; otherwise only the steady
        // trigger can be due, and nothing is counted unless it is.
        let due_before_count = if recorded_pressure {
            !pressure_retry_pending
        } else if continuation {
            self.steady_removal_continuable(now)?
        } else {
            self.steady_removal_due(now)?
        };
        if !due_before_count {
            return Ok((None, None));
        }
        if budget < ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE {
            if !recorded_pressure {
                // Due but no time left in this run: do not let the next
                // broker open respawn the worker for it at once.
                self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
            }
            return Ok((None, None));
        }
        // The worker can afford a fresh count; it also refreshes the
        // recorded one that broker opens read. Only the registrations are
        // read; under recorded pressure an unreadable registration directory
        // falls back to the full count as before, and without pressure the
        // slice goes on without a count rather than listing every checkout.
        let count_started = Instant::now();
        let usage = match self.registered_checkout_usage() {
            Some(usage) => Ok(usage),
            None if self.recorded_checkout_capacity_pressure() => self.worktree_checkout_usage(),
            None => Ok(None),
        };
        let count_ms = u64::try_from(count_started.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_count",
            count_started.elapsed(),
        );
        match usage {
            Ok(Some((count, maximum))) => self.record_checkout_usage(count, maximum),
            // No limit configured: there is never pressure, but landed
            // checkouts still go.
            Ok(None) => {}
            Err(_) => {
                if !recorded_pressure {
                    self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
                }
                return Ok((None, None));
            }
        }
        // The fresh count, against the limit configured now, picks the
        // trigger; a count recorded against another limit (or with the limit
        // since disabled) never makes a slice `pressure`.
        let trigger = if self.recorded_checkout_capacity_pressure_at_current_limit() {
            CheckoutRemovalTrigger::Pressure
        } else {
            CheckoutRemovalTrigger::Steady
        };
        let due = match trigger {
            CheckoutRemovalTrigger::Pressure => !pressure_retry_pending,
            // Already proved due unless the count just ended pressure.
            CheckoutRemovalTrigger::Steady => {
                !recorded_pressure
                    || if continuation {
                        self.steady_removal_continuable(now)?
                    } else {
                        self.steady_removal_due(now)?
                    }
            }
        };
        if !due {
            return Ok((None, None));
        }
        // At most `HOST_JUDGING_PERMITS` repositories judge at once on this
        // machine. Taken with nothing else held (the deleter slot is given
        // back after every deletion), before the GC lock: permit, then GC
        // lock, then deleter slot, always in that order and every wait
        // bounded. With every permit taken the slice ends with a short retry.
        let permit_started = Instant::now();
        let Some(_judging_permit) = unattended_pacing::take_judging_permit() else {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_judge_permit_busy",
                permit_started.elapsed(),
            );
            let retry_after = now_ms()
                .saturating_add(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)
                .to_string();
            match trigger {
                CheckoutRemovalTrigger::Pressure => self.artifact_sweep_meta_set(
                    ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY,
                    &retry_after,
                )?,
                CheckoutRemovalTrigger::Steady => {
                    self.defer_steady_removal(ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS)?;
                }
            }
            self.write_artifact_sweep_worker_status(&format!(
                "capacity_removal judge_permit_busy waited_ms={}; retry in {} ms",
                permit_started.elapsed().as_millis(),
                ARTIFACT_WORKER_CAPACITY_REMOVAL_LOCK_BUSY_RETRY_MS
            ))?;
            return Ok((None, None));
        };
        let judge_permit_wait = permit_started.elapsed();
        // Whatever exit the slice takes (a `?` on a failed bookkeeping write
        // included), the deleter slot never outlives it.
        let _slot_release = unattended_pacing::HostDeleterSlotRelease;
        if trigger == CheckoutRemovalTrigger::Steady {
            self.artifact_sweep_meta_set(
                ARTIFACT_WORKER_STEADY_REMOVAL_LAST_RUN_KEY,
                &now.to_string(),
            )?;
        }
        let limits = limits.for_trigger(trigger);
        budget = budget.min(limits.budget);
        crate::phase_telemetry::add(trigger.telemetry_phase(), Duration::ZERO);
        let main_root = self.main_root().to_path_buf();
        // Nothing the slice does, pacer waits included, runs past this.
        let slice_deadline = started + budget;
        let progress_before = self.auto_cleanup_progress_marker()?;
        let mut combined: Option<crate::AutoCleanupReport> = None;
        let mut failure: Option<BrokerOpError> = None;
        let mut paced_wait = Duration::ZERO;
        let mut pressure_wait = Duration::ZERO;
        let mut lock_yield_wait = Duration::ZERO;
        let mut lock_held = Duration::ZERO;
        let mut lock_wait = Duration::ZERO;
        let mut git_removal_time = Duration::ZERO;
        let mut credited_entries = 0u64;
        let mut charged_entries = 0u64;
        let mut unpaid = Duration::ZERO;
        let mut lock_busy = false;
        let mut host_deleter_busy = false;
        // A refusal left by an earlier deletion gate is not this slice's.
        unattended_pacing::take_deletion_refusal();
        let mut passes = 0usize;
        let mut kept_only_passes = 0usize;
        let mut removal_failures = 0usize;
        let mut examined = 0usize;
        let mut selected = 0usize;
        let mut priority_examined = 0usize;
        let mut priority_removed = 0usize;
        let mut lap_removed = 0usize;
        let mut scan_ms = 0u64;
        let mut selection_ms = 0u64;
        let mut apply_ms = 0u64;
        let mut inventory_unavailable = false;
        let mut probe_ms = 0u64;
        let mut gate_checks = crate::auto_cleanup::AutoCleanupGateChecks::default();
        let mut inventory_wait = None;
        let mut memo_skips = 0usize;
        let mut priority_memo_skips = 0usize;
        let mut db_in_grace = 0usize;
        let mut db_session_open = 0usize;
        let mut priority_db_skips = 0usize;
        let mut memo_hits = crate::auto_cleanup::AutoCleanupMemoHits::default();
        let mut check_timings = crate::auto_cleanup::AutoCleanupCheckTimings::default();
        // Steady only: a pass reached the end of the lap, and some pass moved
        // the lap cursor or judged a checkout.
        let mut lap_completed = false;
        let mut lap_progressed = false;
        // A pre-pass check found load still elevated after its bounded wait:
        // the slice runs throttled, one removal at most.
        let mut throttled = false;
        // A pre-pass check found memory at the warning level after its
        // bounded wait: throttled as for load, with the longer gap.
        let mut memory_warning_throttled = false;
        // The budget left when the slice last reached its pre-pass pressure
        // check; `None` when it never did.
        let mut remaining_at_check: Option<Duration> = None;
        // The pacer's memory and load waits so far in this worker run; the
        // slice reports its own share.
        let pacing_before = unattended_pacing::current_summary(0);
        // When the last pass returned, how long it held the GC lock, and
        // whether Git deleted anything in it.
        let mut last_pass: Option<(Instant, Duration, bool)> = None;
        let pre_selection_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stop = loop {
            let removed_so_far = combined.as_ref().map_or(0, |report| report.removed.len());
            if removed_so_far >= limits.removals {
                break CapacitySliceStop::Cap;
            }
            if kept_only_passes >= limits.kept_only_passes {
                break CapacitySliceStop::KeptOnlyLimit;
            }
            if throttled && removed_so_far >= ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS {
                break if memory_warning_throttled {
                    CapacitySliceStop::MemoryWarningThrottled
                } else {
                    CapacitySliceStop::LoadThrottled
                };
            }
            // Leave the GC lock free long enough for a waiter's poll, and
            // after a pass that deleted, at least as long as it held the
            // lock, pacer wait included.
            if let Some((ended, held, deleted)) = last_pass {
                let rest = capacity_lock_gap(held, deleted).saturating_sub(ended.elapsed());
                let rest = rest.min(slice_deadline.saturating_duration_since(Instant::now()));
                if !rest.is_zero() {
                    std::thread::sleep(rest);
                    lock_yield_wait += rest;
                }
            }
            let remaining = budget.saturating_sub(started.elapsed());
            if let Some(stop) = capacity_slice_stop_before_pass(remaining, || {
                foreground_gc_lock_waiter(&main_root).is_some()
            }) {
                break stop;
            }
            // No removal starts under memory pressure; load only throttles.
            remaining_at_check = Some(remaining);
            let gate_started = Instant::now();
            let verdict = unattended_pacing::unattended_pressure_check(Some(slice_deadline));
            pressure_wait += gate_started.elapsed();
            match verdict {
                // Memory pressure lasted, whether the pacer's pause budget
                // or the slice's deadline ran out first.
                unattended_pacing::PressureVerdict::MemoryBackoff => {
                    break CapacitySliceStop::MemoryBackoff;
                }
                unattended_pacing::PressureVerdict::LoadThrottled => {
                    throttled = true;
                    if removed_so_far >= ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS {
                        break if memory_warning_throttled {
                            CapacitySliceStop::MemoryWarningThrottled
                        } else {
                            CapacitySliceStop::LoadThrottled
                        };
                    }
                }
                // Warning-level memory slows removal, it does not stop it.
                unattended_pacing::PressureVerdict::MemoryWarningThrottled => {
                    throttled = true;
                    memory_warning_throttled = true;
                    if removed_so_far >= ARTIFACT_WORKER_LOAD_THROTTLED_REMOVALS {
                        break CapacitySliceStop::MemoryWarningThrottled;
                    }
                }
                unattended_pacing::PressureVerdict::Clear => {}
            }
            let remaining = budget.saturating_sub(started.elapsed());
            if remaining < ARTIFACT_WORKER_CAPACITY_REMOVAL_MIN_SLICE {
                break CapacitySliceStop::Budget;
            }
            crate::auto_cleanup::take_git_removal_time();
            let lap_before = if trigger == CheckoutRemovalTrigger::Steady {
                let position = self.capacity_removal_lap_position()?;
                Some((position.after_session_id, position.high_water_session_id))
            } else {
                None
            };
            // Whether this repository's retirement lane process was alive
            // (it inspects one checkout at a time on the volume) while this
            // pass judged: the overlap of the two lanes' Git reads, measured
            // per pass (counter with the pass's time).
            let lane_live = crate::host_state::resolve_host_state_dir()
                .is_some_and(|(host_dir, _)| self.checkout_retirement_lane_present(&host_dir));
            let pass_started = Instant::now();
            let pass = {
                let _span = crate::phase_telemetry::span("artifact_worker_capacity_removal");
                self.auto_cleanup_for_checkout_capacity(
                    Duration::ZERO,
                    remaining.min(limits.pass_budget),
                    Some(1),
                    true,
                    trigger.selection(),
                )
            };
            let pass_elapsed = pass_started.elapsed();
            if lane_live {
                crate::phase_telemetry::add(
                    "artifact_worker_capacity_removal_pass_while_retirement_lane_live",
                    pass_elapsed,
                );
            }
            let pass_git_removal = crate::auto_cleanup::take_git_removal_time();
            git_removal_time += pass_git_removal;
            let pass = match pass {
                Ok(pass) => pass,
                Err(error) => {
                    lock_held += pass_elapsed;
                    failure = Some(error);
                    break CapacitySliceStop::Failed;
                }
            };
            let pass_ms = u64::try_from(pass_elapsed.as_millis()).unwrap_or(u64::MAX);
            let Some(pass) = pass else {
                lock_wait += pass_elapsed;
                lock_busy = true;
                break CapacitySliceStop::LockBusy;
            };
            // The pass took the GC lock first and released it on return.
            lock_held += pass_elapsed;
            last_pass = Some((
                Instant::now(),
                pass_elapsed,
                !pass.removed.is_empty() || !pass_git_removal.is_zero(),
            ));
            passes += 1;
            crate::phase_telemetry::add("artifact_worker_capacity_removal_pass", Duration::ZERO);
            let pass_lanes = pass.lanes.unwrap_or_default();
            memo_skips += pass_lanes.removal_memo_skips;
            priority_memo_skips += pass_lanes.removal_priority_memo_skips;
            db_in_grace += pass_lanes.removal_db_in_grace;
            db_session_open += pass_lanes.removal_db_session_open;
            priority_db_skips += pass_lanes.removal_priority_db_skips;
            memo_hits.absorb(&pass_lanes.removal_memo_hits);
            check_timings.absorb(&pass_lanes.removal_check_timings);
            // Steady: where the lap stands after this pass.
            let mut lap_ended = false;
            let mut cursor_moved = false;
            if let Some(before) = lap_before {
                let after = self.capacity_removal_lap_position()?;
                lap_ended = !pass_lanes.removal_inventory_unavailable
                    && after.index_complete
                    && after.lap_remaining == 0;
                cursor_moved = before != (after.after_session_id, after.high_water_session_id);
                lap_completed |= lap_ended;
                lap_progressed |= cursor_moved || pass_lanes.removal_examined > 0;
            }
            examined += pass_lanes.removal_examined;
            selected += pass_lanes.removal_selected;
            scan_ms = scan_ms.saturating_add(pass_lanes.removal_scan_ms);
            selection_ms = selection_ms.saturating_add(pass_lanes.removal_elapsed_ms);
            apply_ms =
                apply_ms.saturating_add(pass_ms.saturating_sub(pass_lanes.removal_elapsed_ms));
            inventory_unavailable |= pass_lanes.removal_inventory_unavailable;
            probe_ms = probe_ms.saturating_add(pass_lanes.removal_probe_ms);
            gate_checks.absorb(&pass_lanes.removal_gate_checks);
            if pass_lanes.removal_inventory_wait.is_some() {
                inventory_wait = pass_lanes.removal_inventory_wait;
            }
            let removed_now = pass.removed.len();
            priority_examined += pass_lanes.removal_priority_examined;
            // A pass selects one checkout at most: a removal belongs to the
            // lane that selected it.
            if pass_lanes.removal_priority_selected > 0 {
                priority_removed += removed_now;
            } else {
                lap_removed += removed_now;
            }
            // A pass that selected a checkout and removed nothing: it was kept
            // or deferred at the last step.
            if removed_now == 0 && pass_lanes.removal_selected > 0 {
                kept_only_passes += 1;
            }
            let removed_ids = pass
                .removed
                .iter()
                .flat_map(|checkout| checkout.sessions.iter().copied())
                .collect::<Vec<_>>();
            if !removed_ids.is_empty()
                && let Err(error) = self
                    .store()
                    .complete_checkout_cleanup_requests_after_removal(&removed_ids, now_ms())
            {
                failure = Some(error.into());
            }
            // Throttle: no lock is held here. Wait out what Git just deleted,
            // at the configured rate, under the same memory back-off and
            // load throttle, before the next removal. The bucket measures
            // from when Git began deleting, so only Git's own removal time
            // is credited.
            let mut entries = crate::auto_cleanup::estimated_removed_entries(&main_root, &pass);
            if !pass_git_removal.is_zero() {
                // Git spent time deleting a checkout it then failed to
                // remove: what it deleted is paid for like a removal.
                let failed_entries =
                    crate::auto_cleanup::estimated_failed_removal_entries(&main_root, &pass);
                if failed_entries > 0 {
                    removal_failures += 1;
                    entries = entries.saturating_add(failed_entries);
                }
            }
            let paced_started = Instant::now();
            let charge = unattended_pacing::charge_bulk_unattended_removal(
                entries,
                pass_git_removal,
                Some(slice_deadline),
            );
            paced_wait += paced_started.elapsed();
            // The removal and its charge are done: the machine's deleter slot
            // goes back before the lock gap and the next pass's judging.
            unattended_pacing::release_host_deleter_slot();
            credited_entries = credited_entries.saturating_add(charge.credited);
            charged_entries = charged_entries.saturating_add(charge.charged);
            combined = Some(match combined.take() {
                None => pass,
                Some(mut so_far) => {
                    so_far.removed.extend(pass.removed);
                    so_far.kept.extend(pass.kept);
                    so_far.deferred = pass.deferred;
                    so_far.lanes = pass.lanes;
                    so_far
                }
            });
            if failure.is_some() {
                break CapacitySliceStop::Failed;
            }
            // Apply put its removal off at the last step: another
            // repository's worker kept the deleter slot through the bounded
            // wait (the slice ends with a short retry, the group is judged
            // again first), or memory pressure rose (the hard stop).
            match unattended_pacing::take_deletion_refusal() {
                Some(unattended_pacing::DeletionGate::HostDeleterBusy) => {
                    host_deleter_busy = true;
                    break CapacitySliceStop::HostDeleterBusy;
                }
                Some(unattended_pacing::DeletionGate::MemoryBackoff) => {
                    break CapacitySliceStop::MemoryBackoff;
                }
                Some(unattended_pacing::DeletionGate::Proceed) | None => {}
            }
            if charge.memory_backoff {
                break CapacitySliceStop::MemoryBackoff;
            }
            if !charge.unpaid.is_zero() {
                unpaid = charge.unpaid;
                break CapacitySliceStop::SliceDeadline;
            }
            if removal_failures >= ARTIFACT_WORKER_CAPACITY_REMOVAL_FAILURES {
                break CapacitySliceStop::RemovalFailures;
            }
            // A pass that selected a checkout apply then kept (an open file,
            // an artifact-use marker, a failed removal) did not judge the
            // rest: the selected group is remembered or behind the cursor, so
            // the next pass moves on instead of ending the slice on it. A
            // kept checkout costs none of the removal allowance, but such
            // passes are bounded by `kept_only_passes`.
            // A steady pass that selected nothing but moved the lap on is
            // progress, not an empty slice: the slice goes on (within its
            // budget, the lock gap, the foreground yield and the pacer, all
            // checked again before the next pass) until the lap ends.
            if removed_now == 0 && pass_lanes.removal_selected == 0 {
                if lap_before.is_none() {
                    break CapacitySliceStop::NothingSelected;
                }
                if let Some(stop) =
                    steady_pass_continues(lap_ended, cursor_moved, pass_lanes.removal_examined)
                {
                    break stop;
                }
            }
        };
        // Whatever exit the loop took, the slot is not held past it.
        unattended_pacing::release_host_deleter_slot();
        let yielded = stop == CapacitySliceStop::YieldedToForeground;
        // Which pressure the slice saw and how long it waited for each,
        // gates and removal charges together; and its share of the host
        // deleter slot.
        let pacing_after = unattended_pacing::current_summary(0);
        let (memory_wait_ms, load_wait_ms, memory_warning_wait_ms) =
            match (&pacing_before, &pacing_after) {
                (Some(before), Some(after)) => (
                    after.memory_pause_ms.saturating_sub(before.memory_pause_ms),
                    after.load_pause_ms.saturating_sub(before.load_pause_ms),
                    after
                        .memory_warning_pause_ms
                        .saturating_sub(before.memory_warning_pause_ms),
                ),
                _ => (0, 0, 0),
            };
        let host_slot_busy = match (&pacing_before, &pacing_after) {
            (Some(before), Some(after)) => {
                after.host_slot_busy.saturating_sub(before.host_slot_busy)
            }
            _ => 0,
        };
        let (host_slot_wait_ms, host_slot_held_ms, host_slot_deleting_ms) =
            match (&pacing_before, &pacing_after) {
                (Some(before), Some(after)) => (
                    after
                        .host_lock_wait_ms
                        .saturating_sub(before.host_lock_wait_ms),
                    after
                        .host_slot_held_ms
                        .saturating_sub(before.host_slot_held_ms),
                    after
                        .host_slot_deleting_ms
                        .saturating_sub(before.host_slot_deleting_ms),
                ),
                _ => (0, 0, 0),
            };
        let pressure = SlicePressure {
            memory: stop == CapacitySliceStop::MemoryBackoff
                || memory_wait_ms > 0
                || memory_warning_throttled
                || memory_warning_wait_ms > 0,
            load: (throttled && !memory_warning_throttled) || load_wait_ms > 0,
        };
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_memory_wait",
            Duration::from_millis(memory_wait_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_load_wait",
            Duration::from_millis(load_wait_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_memory_warning_wait",
            Duration::from_millis(memory_warning_wait_ms),
        );
        if memory_warning_throttled {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_memory_warning_throttled",
                Duration::ZERO,
            );
        }
        if throttled {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_throttled",
                Duration::ZERO,
            );
        }
        crate::phase_telemetry::add("artifact_worker_capacity_removal_paced", paced_wait);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_pressure_wait",
            pressure_wait,
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_lock_yield",
            lock_yield_wait,
        );
        crate::phase_telemetry::add("artifact_worker_capacity_removal_lock_held", lock_held);
        crate::phase_telemetry::add("artifact_worker_capacity_removal_lock_wait", lock_wait);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_host_slot_wait",
            Duration::from_millis(host_slot_wait_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_host_slot_held",
            Duration::from_millis(host_slot_held_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_judge_permit_wait",
            judge_permit_wait,
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_git_removal",
            git_removal_time,
        );
        crate::phase_telemetry::add(stop.telemetry_phase(), Duration::ZERO);
        if lock_busy {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_lock_busy",
                Duration::ZERO,
            );
        }
        let removed = combined.as_ref().map_or(0, |report| report.removed.len());
        let position = self.capacity_removal_lap_position()?;
        // A selection is progress too: its group is now remembered or behind
        // the cursor, so the next slice judges others.
        let progressed = self.auto_cleanup_progress_marker()? != progress_before || selected > 0;
        let lap_unfinished =
            inventory_unavailable || !position.index_complete || position.lap_remaining > 0;
        // Nothing removable: wait before pressure alone runs another slice.
        // The lock busy (or yielded to a foreground waiter), or a lap that
        // moved but did not end: a short wait, so the rest of the lap is
        // judged soon without broker opens respawning the worker into the
        // same held lock.
        // Another repository's worker keeping the host deleter slot is a
        // held lock too: a short retry, no idle streak.
        let lock_contended = lock_busy || yielded || host_deleter_busy;
        let selection_ran = capacity_slice_selection_ran(passes, lock_contended);
        // A slice that pressure kept from running any pass judged nothing:
        // it is not an idle lap and not an out-of-time slice.
        // A bounded memory-warning wait that left too little budget blocks
        // like a load wait: a short retry, never the critical back-off.
        let blocked_by = capacity_slice_blocked_by_pressure(
            removed,
            selection_ran,
            stop,
            remaining_at_check,
            SlicePressure {
                load: pressure.load || memory_warning_throttled || memory_warning_wait_ms > 0,
                ..pressure
            },
        );
        let mut idle_streak = 0u32;
        // Steady: whether the slice ended the lap (or moved nothing); only
        // then does the idle streak set its retry.
        let lap_idle = steady_slice_lap_idle(lap_completed, lap_progressed);
        // The lap-based retry before the stop's own floor, and the retry.
        let (lap_retry_ms, retry_ms) = match trigger {
            CheckoutRemovalTrigger::Pressure => {
                let mut retry_ms = capacity_removal_retry_ms(
                    removed,
                    lock_contended,
                    lap_unfinished,
                    progressed,
                    selection_ran,
                );
                // Consecutive slices that never reached selection back off
                // (1, 2, 4, 8, then 10 minutes); any slice that reaches
                // selection resets it.
                let streak = self
                    .artifact_sweep_meta_get(
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
                    )?
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                if let Some(blocked_by) = blocked_by {
                    // Pressure, not time, kept it from selection: the streak
                    // neither grows nor resets.
                    retry_ms = Some(pressure_blocked_retry_ms(blocked_by));
                } else if stop != CapacitySliceStop::MemoryBackoff
                    && slice_made_no_progress(
                        removed,
                        selection_ran,
                        inventory_unavailable,
                        progressed,
                    )
                {
                    let streak = streak.saturating_add(1);
                    retry_ms = Some(out_of_time_retry_ms(streak));
                    self.artifact_sweep_meta_set(
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
                        &streak.to_string(),
                    )?;
                } else if streak != 0 {
                    self.artifact_sweep_meta_set(
                        ARTIFACT_WORKER_CAPACITY_REMOVAL_OUT_OF_TIME_STREAK_KEY,
                        "",
                    )?;
                }
                (
                    retry_ms,
                    capacity_stop_retry_ms(stop, retry_ms, removed, kept_only_passes, unpaid),
                )
            }
            CheckoutRemovalTrigger::Steady => {
                // Removing nothing, for whatever reason short of a held
                // lock, lengthens the wait (5, 10, 20, then 30 minutes); a
                // removal resets it.
                let previous = self
                    .artifact_sweep_meta_get(ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY)?
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                // Only a lap that ended (or could not move) with nothing
                // removed counts toward the idle back-off; an unfinished lap
                // that moved is judged on a minute later.
                idle_streak = if removed > 0 {
                    0
                } else if lock_contended || !lap_idle || blocked_by.is_some() {
                    previous
                } else {
                    previous.saturating_add(1)
                };
                if idle_streak != previous {
                    self.artifact_sweep_meta_set(
                        ARTIFACT_WORKER_STEADY_REMOVAL_IDLE_STREAK_KEY,
                        &idle_streak.to_string(),
                    )?;
                }
                let base = match blocked_by {
                    Some(blocked_by) => pressure_blocked_retry_ms(blocked_by),
                    None => steady_removal_retry_ms(
                        removed,
                        lock_contended,
                        lap_idle,
                        idle_streak.max(1),
                    ),
                };
                let retry =
                    capacity_stop_retry_ms(stop, Some(base), removed, kept_only_passes, unpaid);
                // A wait a stop forced is not shortened by a new landing.
                let hard = lock_contended
                    || matches!(
                        stop,
                        CapacitySliceStop::MemoryBackoff
                            | CapacitySliceStop::MemoryWarningThrottled
                            | CapacitySliceStop::RemovalFailures
                            | CapacitySliceStop::Failed
                            | CapacitySliceStop::SliceDeadline
                    );
                let hard_retry_after = retry
                    .filter(|_| hard)
                    .map(|wait| now_ms().saturating_add(wait).to_string())
                    .unwrap_or_default();
                self.artifact_sweep_meta_set(
                    ARTIFACT_WORKER_STEADY_REMOVAL_HARD_RETRY_AFTER_KEY,
                    &hard_retry_after,
                )?;
                (Some(base), retry)
            }
        };
        // How much the load throttle lengthened the wait (a pressure slice
        // that removed would otherwise run again at once).
        let throttle_gap_ms = if matches!(
            stop,
            CapacitySliceStop::LoadThrottled | CapacitySliceStop::MemoryWarningThrottled
        ) {
            u64::try_from(
                retry_ms
                    .unwrap_or(0)
                    .saturating_sub(lap_retry_ms.unwrap_or(0))
                    .max(0),
            )
            .unwrap_or(0)
        } else {
            0
        };
        let retry_after_ms = retry_ms.map(|wait| now_ms().saturating_add(wait));
        self.artifact_sweep_meta_set(
            match trigger {
                CheckoutRemovalTrigger::Pressure => {
                    ARTIFACT_WORKER_CAPACITY_REMOVAL_RETRY_AFTER_KEY
                }
                CheckoutRemovalTrigger::Steady => ARTIFACT_WORKER_STEADY_REMOVAL_RETRY_AFTER_KEY,
            },
            &retry_after_ms.map(|at| at.to_string()).unwrap_or_default(),
        )?;
        crate::phase_telemetry::value(
            "artifact_worker_capacity_removal_retry",
            Duration::from_millis(retry_ms.map_or(0, |wait| u64::try_from(wait).unwrap_or(0))),
        );
        // The worker run so far: its slices, removals, and how much of its
        // wall time went on Git deleting versus waiting, so back-to-back
        // slices and runs can be read from the slice record and the run's
        // metrics row (slices: `_slice` count; removals:
        // `artifact_worker_capacity_removed` count; deleting: `_git_removal`;
        // waiting: `_waiting`; the throttle gap: `_throttle_gap`).
        let slice_waiting = paced_wait
            .saturating_add(pressure_wait)
            .saturating_add(lock_yield_wait)
            .saturating_add(lock_wait);
        let run = tally_worker_run_slice(worker_started, removed, git_removal_time, slice_waiting);
        let run_elapsed = worker_started.elapsed();
        crate::phase_telemetry::add("artifact_worker_capacity_removal_slice", Duration::ZERO);
        crate::phase_telemetry::add("artifact_worker_capacity_removal_waiting", slice_waiting);
        if throttle_gap_ms > 0 {
            crate::phase_telemetry::add(
                "artifact_worker_capacity_removal_throttle_gap",
                Duration::from_millis(throttle_gap_ms),
            );
        }
        for _ in 0..removed.min(4096) {
            crate::phase_telemetry::add("artifact_worker_capacity_removed", Duration::ZERO);
        }
        let lap_examined = examined.saturating_sub(priority_examined);
        for (phase, count) in [
            (
                "artifact_worker_capacity_removal_priority_examined",
                priority_examined,
            ),
            (
                "artifact_worker_capacity_removal_priority_removed",
                priority_removed,
            ),
            (
                "artifact_worker_capacity_removal_lap_examined",
                lap_examined,
            ),
            ("artifact_worker_capacity_removal_lap_removed", lap_removed),
            (
                "artifact_worker_capacity_removal_priority_memo_skips",
                priority_memo_skips,
            ),
            ("artifact_worker_capacity_removal_memo_skips", memo_skips),
            (
                "artifact_worker_capacity_removal_lap_completed",
                usize::from(lap_completed),
            ),
        ] {
            for _ in 0..count.min(4096) {
                crate::phase_telemetry::add(phase, Duration::ZERO);
            }
        }
        let outcome = if removed > 0 {
            "removed"
        } else if lock_contended {
            "lock_busy"
        } else if blocked_by.is_some() {
            "pressure_before_selection"
        } else if !selection_ran {
            "out_of_time_before_selection"
        } else if inventory_unavailable {
            "inventory_unavailable"
        } else if lap_unfinished {
            "lap_unfinished"
        } else {
            "nothing_removable"
        };
        let telemetry_outcome = match outcome {
            "removed" => "artifact_worker_capacity_removal_outcome_removed",
            "lock_busy" => "artifact_worker_capacity_removal_outcome_lock_busy",
            "inventory_unavailable" => {
                "artifact_worker_capacity_removal_outcome_inventory_unavailable"
            }
            "lap_unfinished" => "artifact_worker_capacity_removal_outcome_lap_unfinished",
            "out_of_time_before_selection" => {
                "artifact_worker_capacity_removal_outcome_out_of_time_before_selection"
            }
            "pressure_before_selection" => {
                "artifact_worker_capacity_removal_outcome_pressure_before_selection"
            }
            _ => "artifact_worker_capacity_removal_outcome_nothing_removable",
        };
        crate::phase_telemetry::add(telemetry_outcome, Duration::ZERO);
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_scan",
            Duration::from_millis(scan_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_selection",
            Duration::from_millis(selection_ms),
        );
        crate::phase_telemetry::add(
            "artifact_worker_capacity_removal_apply",
            Duration::from_millis(apply_ms),
        );
        crate::phase_telemetry::value(
            "artifact_worker_capacity_removal_cache_lane_reserved",
            limits.cache_lane_reserved,
        );
        let duration_ms =
            |duration: Duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let mut slice = crate::auto_cleanup::CapacityRemovalSlice::from_report(combined.as_ref());
        slice.evaluated_at_ms = now_ms();
        slice.trigger = trigger.as_str().to_string();
        slice.priority_examined = priority_examined;
        slice.priority_removed = priority_removed;
        slice.lap_examined = lap_examined;
        slice.lap_removed = lap_removed;
        // The streak only sets the retry of a slice that ended the lap (or
        // moved nothing); while the lap is unfinished and moving the next
        // slice is due a minute later whatever it says.
        slice.empty_laps = idle_streak;
        slice.idle_streak = if trigger == CheckoutRemovalTrigger::Steady && !lap_idle {
            0
        } else {
            idle_streak
        };
        slice.lap_completed = lap_completed;
        slice.priority_memo_skips = priority_memo_skips;
        slice.memo_skips = memo_skips;
        slice.db_in_grace = db_in_grace;
        slice.db_session_open = db_session_open;
        slice.priority_db_skips = priority_db_skips;
        slice.memo_hits = memo_hits;
        slice.check_timings = check_timings;
        slice.continued = continuation;
        let judged = u64::try_from(
            examined
                .saturating_add(db_in_grace)
                .saturating_add(db_session_open),
        )
        .unwrap_or(u64::MAX);
        slice.groups_judged_per_min = judged
            .saturating_mul(60_000)
            .checked_div(selection_ms)
            .unwrap_or(0);
        slice.outcome = outcome.to_string();
        slice.stop_reason = Some(stop.as_str().to_string());
        slice.removal_cap = limits.removals;
        slice.pass_budget_ms = duration_ms(limits.pass_budget);
        slice.examined = examined;
        slice.selected = selected;
        slice.index_complete = position.index_complete;
        slice.lap_remaining = position.lap_remaining;
        slice.cursor_after_session_id = position.after_session_id;
        slice.cursor_high_water_session_id = position.high_water_session_id;
        slice.passes = passes;
        slice.kept_only_passes = kept_only_passes;
        slice.removal_failures = removal_failures;
        slice.budget_ms = duration_ms(budget);
        slice.scan_ms = scan_ms;
        slice.selection_ms = selection_ms;
        slice.apply_ms = apply_ms;
        slice.git_removal_ms = duration_ms(git_removal_time);
        slice.paced_ms = duration_ms(paced_wait);
        slice.pressure_wait_ms = duration_ms(pressure_wait);
        slice.memory_wait_ms = memory_wait_ms;
        slice.load_wait_ms = load_wait_ms;
        slice.pressure_seen = pressure.as_str().map(str::to_string);
        slice.throttled = throttled;
        slice.throttle_gap_ms = throttle_gap_ms;
        slice.run_slices = run.slices;
        slice.run_removed = run.removed;
        slice.run_elapsed_ms = duration_ms(run_elapsed);
        slice.run_deleting_ms = duration_ms(run.deleting);
        slice.run_waiting_ms = duration_ms(run.waiting);
        slice.run_deleting_pct = percent_of(run.deleting, run_elapsed);
        slice.run_waiting_pct = percent_of(run.waiting, run_elapsed);
        slice.lock_yield_ms = duration_ms(lock_yield_wait);
        slice.lock_held_ms = duration_ms(lock_held);
        slice.lock_wait_ms = duration_ms(lock_wait);
        slice.host_slot_wait_ms = host_slot_wait_ms;
        slice.host_slot_held_ms = host_slot_held_ms;
        slice.host_slot_deleting_ms = host_slot_deleting_ms;
        slice.host_slot_busy = host_slot_busy;
        slice.judge_permit_wait_ms = duration_ms(judge_permit_wait);
        slice.pacer_credited_entries = credited_entries;
        slice.pacer_charged_entries = charged_entries;
        slice.pacer_unpaid_ms = duration_ms(unpaid);
        slice.cache_lane_reserved_ms = duration_ms(limits.cache_lane_reserved);
        slice.elapsed_ms = duration_ms(started.elapsed());
        slice.retry_after_ms = retry_after_ms;
        slice.retry_in_ms = retry_ms;
        slice.count_ms = count_ms;
        slice.pre_selection_ms = pre_selection_ms;
        slice.probe_ms = probe_ms;
        slice.gate_checks = gate_checks;
        slice.waiting_on = inventory_wait.map(|wait| wait.as_str().to_string());
        slice.index_after_session_id = position.index_after_session_id;
        slice.index_high_water_session_id = position.index_high_water_session_id;
        if outcome == "out_of_time_before_selection" {
            // Name what used the budget: the checkout count, or the other
            // checks before selection (retry gate, policy, progress marker).
            slice.budget_consumed_by = Some(
                if count_ms.saturating_mul(2) >= pre_selection_ms {
                    "checkout_count"
                } else {
                    "pre_selection"
                }
                .to_string(),
            );
        }
        self.record_capacity_removal_slice(&slice)?;
        self.write_artifact_sweep_worker_status(&format!(
            "capacity_removal removed={removed} kept={} deferred={} examined={examined} lock_busy={lock_busy} paced_ms={} elapsed_ms={} outcome={outcome} stop={} trigger={} passes={passes} lap_completed={lap_completed} pressure={} throttled={throttled} throttle_gap_ms={throttle_gap_ms} run_slices={} run_removed={} run_deleting_pct={} run_waiting_pct={}",
            slice.kept,
            slice.deferred,
            slice.paced_ms,
            slice.elapsed_ms,
            stop.as_str(),
            trigger.as_str(),
            pressure.as_str().unwrap_or("none"),
            slice.run_slices,
            slice.run_removed,
            slice.run_deleting_pct,
            slice.run_waiting_pct
        ))?;
        let summary = CapacitySliceSummary {
            trigger,
            stop,
            lap_unfinished,
            inventory_unavailable,
            selection_ran: passes > 0,
            blocked: blocked_by.is_some(),
        };
        match failure {
            Some(error) => Err(error),
            None => Ok((combined, Some(summary))),
        }
    }
}
