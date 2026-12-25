//! One pass of the background measurement lane.

use super::*;

impl Broker {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn run_preparation_cache_measurement_lane_hooked(
        &mut self,
        host_lock_directory: Option<&Path>,
        bindings: &[crate::broker::PreparationCacheRootBinding],
        resource_db_path: Option<&Path>,
        max_elapsed: Duration,
        before_open: &mut dyn FnMut(super::super::SharedCacheScanOpenTarget),
    ) -> Result<MeasurementLaneOutcome, BrokerOpError> {
        let now = now_ms();
        let (raw, Some(mut request)) = self.read_measurement_request() else {
            return Ok(MeasurementLaneOutcome::NotDue);
        };
        if request.running(now) {
            // Another worker walks for it: never write over its request.
            crate::phase_telemetry::add(
                "preparation_cache_measurement_already_running",
                Duration::ZERO,
            );
            return Ok(MeasurementLaneOutcome::AlreadyRunning);
        }
        if request
            .retry_after_ms
            .is_some_and(|after| still_waiting(after, now))
        {
            return Ok(MeasurementLaneOutcome::NotDue);
        }
        let binding = bindings
            .iter()
            .find(|binding| cache_root_key(&binding.path) == request.cache_root_key);
        if let Some((wait, until)) = binding
            .and_then(|binding| self.deadline_wait_of_store(&request.repository, &binding.path))
            .and_then(|wait| wait.until(now).map(|until| (wait, until)))
        {
            // The request lost its wait (written over by an older broker or a
            // walk that took it over): restore it instead of walking.
            crate::phase_telemetry::add(
                "preparation_cache_measurement_deadline_wait_restored",
                Duration::ZERO,
            );
            request.retry_after_ms = Some(until);
            request.unanswered_deadlines = wait.consecutive;
            request.running_since_ms = None;
            request.running_pid = None;
            let written = self.replace_measurement_request(raw.as_deref(), Some(&request));
            crate::warn_unrecorded(
                "restore the measurement's wait after a deadline",
                written.map(|_| ()),
            );
            return Ok(MeasurementLaneOutcome::NotDue);
        }
        let took_over = request.running_since_ms.is_some();
        let _lane = crate::phase_telemetry::span("preparation_cache_measurement_lane");
        let _host_slot = match acquire_host_measurement_slot(host_lock_directory) {
            HostMeasurementSlot::Held(lock) => lock,
            busy_or_unavailable => {
                let (counter, retry, outcome) = match busy_or_unavailable {
                    HostMeasurementSlot::Busy => (
                        "preparation_cache_measurement_host_busy",
                        RETRY_AFTER_HOST_BUSY_MS,
                        MeasurementLaneOutcome::HostBusy,
                    ),
                    _ => (
                        "preparation_cache_measurement_host_lock_unavailable",
                        RETRY_AFTER_INTERRUPTION_MS,
                        MeasurementLaneOutcome::HostLockUnavailable,
                    ),
                };
                crate::phase_telemetry::add(counter, Duration::ZERO);
                request.retry_after_ms = Some(now.saturating_add(retry));
                let written = self.replace_measurement_request(raw.as_deref(), Some(&request));
                crate::warn_unrecorded(
                    "defer the shared-cache background measurement",
                    written.map(|_| ()),
                );
                return Ok(outcome);
            }
        };
        let running_since_ms = now_ms();
        request.attempts = request.attempts.saturating_add(1);
        request.retry_after_ms = None;
        request.running_since_ms = Some(running_since_ms);
        request.running_pid = Some(std::process::id());
        let attempt = request.attempts;
        if !self
            .replace_measurement_request(raw.as_deref(), Some(&request))
            .unwrap_or(false)
        {
            // Another worker or a prepare changed it meanwhile: next pass.
            return Ok(MeasurementLaneOutcome::NotDue);
        }
        if took_over {
            crate::phase_telemetry::add(
                "preparation_cache_measurement_took_over_stale",
                Duration::ZERO,
            );
        }
        crate::phase_telemetry::add(
            if attempt > 1 {
                "preparation_cache_measurement_restarted"
            } else {
                "preparation_cache_measurement_started"
            },
            Duration::ZERO,
        );
        let cpu_before = thread_cpu_time();
        let pacing_before = unattended_pacing::current_summary(now_ms());
        let started = Instant::now();
        let run = match binding {
            None => Err(Interrupted::new(
                MeasurementInterruptionReason::RootChanged,
                Some("the cache root is no longer bound to this repository".into()),
            )),
            Some(binding) => match binding.validate() {
                Err(_) => Err(Interrupted::new(
                    MeasurementInterruptionReason::RootUnavailable,
                    Some("the captured cache root changed".into()),
                )),
                Ok(()) => measure_store(MeasureRequest {
                    cache_root: &binding.path,
                    binding_identity: binding.identity.as_deref(),
                    expected_root_identity: request.root_identity.as_deref(),
                    repository: &request.repository,
                    budget: request.budget_bytes,
                    resource_db_path,
                    max_elapsed,
                    before_open,
                }),
            },
        };
        let duration = started.elapsed();
        let duration_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
        let pacing_after = unattended_pacing::current_summary(now_ms());
        let pause = |pick: fn(&unattended_pacing::UnattendedPacingSummary) -> u64| {
            pacing_after
                .as_ref()
                .map_or(0, pick)
                .saturating_sub(pacing_before.as_ref().map_or(0, pick))
        };
        let memory_pause_ms = pause(|summary| summary.memory_pause_ms);
        let load_pause_ms = pause(|summary| summary.load_pause_ms);
        let scan_sleep_ms = pause(|summary| summary.scan_limiter_sleep_ms);
        crate::phase_telemetry::add("preparation_cache_measurement_walk", duration);
        if let Some(cpu) = thread_cpu_time()
            .zip(cpu_before)
            .and_then(|(after, before)| after.checked_sub(before))
        {
            crate::phase_telemetry::add("preparation_cache_measurement_walk_cpu", cpu);
        }
        let (walked_entries, walked_bytes) = match &run {
            Ok(measured) => (measured.entries, measured.bytes),
            Err(interrupted) => (interrupted.entries, interrupted.bytes),
        };
        crate::phase_telemetry::attach(
            "preparation_cache_measurement_progress",
            serde_json::json!({ "entries": walked_entries, "bytes": walked_bytes }),
        );
        crate::phase_telemetry::add(
            "preparation_cache_measurement_pacer_memory_pause",
            Duration::from_millis(memory_pause_ms),
        );
        crate::phase_telemetry::add(
            "preparation_cache_measurement_pacer_load_wait",
            Duration::from_millis(load_pause_ms),
        );
        crate::phase_telemetry::add(
            "preparation_cache_measurement_scan_limiter_sleep",
            Duration::from_millis(scan_sleep_ms),
        );
        let completed_at_ms = now_ms();
        match run {
            Ok(measured) => {
                let per_second = |count: u64| {
                    count
                        .saturating_mul(1_000)
                        .checked_div(duration_ms.max(1))
                        .unwrap_or(0)
                };
                let previous = self.shared_cache_measurement_result();
                let mut result = SharedCacheMeasurement {
                    schema: RESULT_SCHEMA.into(),
                    repository: request.repository.clone(),
                    cache_root_key: request.cache_root_key.clone(),
                    root_identity: measured.root_identity,
                    store_identity: measured.store_identity,
                    budget_bytes: request.budget_bytes,
                    outcome: measured.outcome,
                    complete: measured.complete,
                    bytes: measured.bytes,
                    entries: measured.entries,
                    skipped_entries: measured.skipped,
                    concurrent_activity: measured.concurrent_activity,
                    over_budget_walks: 0,
                    over_budget_confirmed: false,
                    started_at_ms: running_since_ms,
                    completed_at_ms,
                    duration_ms,
                    entries_per_second: per_second(measured.entries),
                    bytes_per_second: per_second(measured.bytes),
                    pacer_memory_pause_ms: memory_pause_ms,
                    pacer_load_pause_ms: load_pause_ms,
                    pacer_scan_limiter_sleep_ms: scan_sleep_ms,
                    attempt,
                    trusted_for_ms: MIN_TRUST_MS,
                    trust_reason: String::new(),
                    used_at_ms: None,
                    times_used: 0,
                };
                if result.outcome == MeasurementOutcome::OverBudget {
                    let earlier = previous
                        .as_ref()
                        .filter(|previous| {
                            previous.outcome == MeasurementOutcome::OverBudget
                                && previous.same_store(&result)
                        })
                        .map_or(0, |previous| previous.over_budget_walks);
                    result.over_budget_walks = earlier.saturating_add(1);
                    result.over_budget_confirmed =
                        result.over_budget_walks >= OVER_BUDGET_CONFIRMATIONS;
                }
                let (trusted_for_ms, trust_reason) = trust_for(previous.as_ref(), &result);
                result.trusted_for_ms = trusted_for_ms;
                result.trust_reason = trust_reason.to_string();
                let value = serde_json::to_string(&result)?;
                self.store().meta_set(RESULT_KEY, &value)?;
                // Any completed walk of the waiting store ends its wait, an
                // unconfirmed over budget included; an absent store does not.
                self.end_deadline_wait(
                    &result.repository,
                    &result.cache_root_key,
                    result.store_identity.as_deref(),
                );
                let awaiting_confirmation = result.outcome == MeasurementOutcome::OverBudget
                    && !result.over_budget_confirmed;
                // Clear the request (a coalesce during the walk is answered
                // by it), or turn it into the confirming walk.
                self.finish_measurement_request(attempt, running_since_ms, |current| {
                    awaiting_confirmation.then(|| SharedCacheMeasurementRequest {
                        reason: "confirm_over_budget".into(),
                        queued_at_ms: completed_at_ms,
                        times_queued: 1,
                        attempts: 0,
                        retry_after_ms: Some(completed_at_ms.saturating_add(CONFIRMATION_DELAY_MS)),
                        last_interruption: None,
                        consecutive_failures: 0,
                        failure_store_identity: None,
                        unanswered_deadlines: 0,
                        ..current
                    })
                });
                crate::phase_telemetry::add(
                    match (result.outcome, result.over_budget_confirmed) {
                        (MeasurementOutcome::WithinBudget, _) => {
                            "preparation_cache_measurement_completed_within_budget"
                        }
                        (MeasurementOutcome::OverBudget, true) => {
                            "preparation_cache_measurement_completed_over_budget"
                        }
                        (MeasurementOutcome::OverBudget, false) => {
                            "preparation_cache_measurement_completed_over_budget_unconfirmed"
                        }
                        (MeasurementOutcome::WithinMargin, _) => {
                            "preparation_cache_measurement_completed_within_margin"
                        }
                    },
                    Duration::ZERO,
                );
                if result.concurrent_activity {
                    crate::phase_telemetry::add(
                        "preparation_cache_measurement_concurrent_activity",
                        Duration::ZERO,
                    );
                }
                let summary = format!(
                    "{} ({} bytes, {} entries{}{})",
                    result.outcome.as_str(),
                    result.bytes,
                    result.entries,
                    if result.complete {
                        ""
                    } else {
                        ", stopped once over the margin"
                    },
                    if result.concurrent_activity {
                        ", concurrent activity"
                    } else {
                        ""
                    }
                );
                let settles = result.outcome == MeasurementOutcome::WithinBudget
                    || result.over_budget_confirmed;
                if result.over_budget_confirmed
                    && let Some(binding) = binding
                {
                    self.make_shared_cache_budget_check_due(&binding.path, completed_at_ms);
                }
                self.note_background_measurement_on_inconclusive_record(
                    settles.then_some(&result),
                    if settles {
                        format!("settled by a background measurement: {summary}")
                    } else if awaiting_confirmation {
                        format!(
                            "a background measurement found {summary}; a confirming walk is queued before any rotation"
                        )
                    } else {
                        format!(
                            "a background measurement found {summary}: over the budget but within the {BACKGROUND_MARGIN_PERCENT}% margin, so the store is kept"
                        )
                    },
                );
                Ok(MeasurementLaneOutcome::Completed(result))
            }
            Err(interrupted) => {
                crate::phase_telemetry::add(interrupted.reason.counter(), Duration::ZERO);
                let interruption = SharedCacheMeasurementInterruption {
                    reason: interrupted.reason,
                    detail: interrupted.detail.clone(),
                    at_ms: completed_at_ms,
                    attempt,
                    entries: interrupted.entries,
                    bytes: interrupted.bytes,
                    duration_ms,
                    pacer_memory_pause_ms: memory_pause_ms,
                    pacer_load_pause_ms: load_pause_ms,
                };
                self.reset_over_budget_confirmation();
                let reason = interrupted.reason;
                let store_identity = interrupted.store_identity.clone();
                let deadline_delay = store_identity
                    .as_deref()
                    .filter(|_| reason == MeasurementInterruptionReason::Deadline)
                    .map(|identity| self.begin_deadline_wait(&request, identity, completed_at_ms));
                let mut retry_after_ms = None;
                self.finish_measurement_request(attempt, running_since_ms, |mut current| {
                    if reason.drops_request() {
                        return None;
                    }
                    let mut delay = RETRY_AFTER_INTERRUPTION_MS;
                    if reason.backs_off() {
                        // Reset when the store changed since the last failure.
                        current.consecutive_failures =
                            if current.failure_store_identity == store_identity {
                                current.consecutive_failures.saturating_add(1)
                            } else {
                                1
                            };
                        current.failure_store_identity = store_identity.clone();
                        delay = deadline_delay
                            .unwrap_or_else(|| retry_delay_ms(current.consecutive_failures));
                    }
                    current.retry_after_ms = Some(completed_at_ms.saturating_add(delay));
                    current.last_interruption = Some(interruption.clone());
                    Some(current)
                });
                if !reason.drops_request() {
                    retry_after_ms = self
                        .shared_cache_measurement_request()
                        .and_then(|request| request.retry_after_ms);
                }
                self.note_background_measurement_on_inconclusive_record(
                    None,
                    format!(
                        "background measurement attempt {attempt} interrupted ({}) after {} entries and {} bytes{}",
                        interruption.reason.as_str(),
                        interruption.entries,
                        interruption.bytes,
                        match retry_after_ms {
                            _ if reason.drops_request() => {
                                "; the next inconclusive check queues the current root".to_string()
                            }
                            Some(after) => format!("; it restarts after {after} (ms since epoch)"),
                            None => String::new(),
                        }
                    ),
                );
                Ok(MeasurementLaneOutcome::Interrupted(interruption))
            }
        }
    }
}
