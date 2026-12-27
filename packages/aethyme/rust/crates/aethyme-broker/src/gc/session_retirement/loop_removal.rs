//! The retirement worker loop.

use super::*;

impl Broker {
    pub(in super::super) fn run_session_retirement_recovery_worker_loop(
        &mut self,
        request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
    ) -> Result<(), BrokerOpError> {
        let started_at = Instant::now();
        let mut passes = 0usize;
        let mut aggregate = crate::AutoCleanupReport::default();
        let mut has_unresolved_retirement_reasons = false;
        let mut continuation_reason = None;
        loop {
            let remaining = max_duration.map(|limit| limit.saturating_sub(started_at.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_time_limit passes={passes}"),
                )?;
                return Ok(());
            }
            if max_passes.is_some_and(|limit| passes >= limit) {
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_pass_limit passes={passes}"),
                )?;
                return Ok(());
            }
            // A retirement pass takes the GC lock too: let a waiting
            // foreground command (`start` at the checkout limit, `gc apply`)
            // have it first, and give up the rest of this tranche when it is
            // still waiting.
            let root = self.main_root().to_path_buf();
            let waited = wait_out_foreground_gc_lock_waiter(
                &root,
                remaining
                    .unwrap_or(GC_LOCK_FOREGROUND_WAIT)
                    .min(GC_LOCK_FOREGROUND_WAIT),
                "session_retirement_yielded_to_foreground",
            );
            if !waited.is_zero() && foreground_gc_lock_waiter(&root).is_some() {
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_yielded_to_foreground passes={passes}"),
                )?;
                return Ok(());
            }
            let remaining = remaining.map(|remaining| remaining.saturating_sub(waited));
            // Critical memory pressure stops the run between passes,
            // resumably; a memory warning and load only slow it (the pacer's
            // bounded wait).
            if passes > 0
                && unattended_pacing::unattended_pressure_check(
                    remaining.map(|remaining| Instant::now() + remaining),
                ) == unattended_pacing::PressureVerdict::MemoryBackoff
            {
                crate::phase_telemetry::add("session_retirement_memory_backoff", Duration::ZERO);
                if let Some(reason) = continuation_reason.take() {
                    aggregate.deferred = aggregate.deferred.saturating_add(1);
                    aggregate.retirement_deferred_reasons.push(reason);
                }
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_memory_backoff passes={passes}"),
                )?;
                return Ok(());
            }
            passes = passes.saturating_add(1);
            let pass_budget = remaining
                .map(|remaining| remaining.min(SESSION_RETIREMENT_WORKER_PASS_BUDGET))
                .unwrap_or(SESSION_RETIREMENT_WORKER_PASS_BUDGET);
            let deadline = Instant::now() + pass_budget;
            let mut yielded = false;
            let pass =
                self.session_retirement_recovery_pass(request_generation, deadline, &mut yielded)?;
            let (report, pass_lock) = match pass {
                Some(pass) => pass,
                None => {
                    let (requested, completed) = self.session_retirement_request_state()?;
                    if requested == request_generation && completed < request_generation {
                        if let Some(reason) = continuation_reason.take() {
                            aggregate.deferred = aggregate.deferred.saturating_add(1);
                            aggregate.retirement_deferred_reasons.push(reason);
                        }
                        self.record_auto_cleanup_report(&aggregate)?;
                        if yielded {
                            // As the yield before the pass: the waiter is a
                            // foreground command, the request waits for it.
                            self.defer_session_retirement_request(
                                request_generation,
                                &format!(
                                    "session_retirement_yielded_to_foreground passes={passes}"
                                ),
                            )?;
                        } else {
                            self.defer_session_retirement_request_for(
                                request_generation,
                                "session_retirement_lock_busy",
                                SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
                            )?;
                        }
                    }
                    return Ok(());
                }
            };
            let process_table_denied =
                crate::stale_session_policy::last_pass_process_table_denied();
            // Sessions whose verdict did not need the process listing were
            // judged anyway: a closed or landed session, or a keep for any
            // other reason. Only the holder checks were deferred.
            let judged_without_listing = report.sessions_retired > 0
                || report.landed_sessions_examined > 0
                || report.abandonment_sessions_closed > 0
                || report
                    .abandonment_sessions_kept
                    .values()
                    .any(|count| *count > 0);
            if process_table_denied && judged_without_listing {
                // Keep going: the next pass judges the sessions after these.
                // Only the sessions kept as `holder_process_table_denied`
                // wait for a worker that can list processes.
                crate::phase_telemetry::add(
                    "session_retirement_continued_process_table_denied",
                    Duration::ZERO,
                );
            }
            if process_table_denied && !judged_without_listing {
                // This worker inherited a sandboxed caller's sandbox and
                // cannot list processes, and this pass judged nothing else:
                // another pass would only defer every session again. Stop
                // the lane with the request pending (the refusal is recorded
                // for `broker status`), so the next worker, started by a
                // command that can list processes or by the managed sweep,
                // judges them.
                crate::phase_telemetry::add(
                    "session_retirement_stopped_process_table_denied",
                    Duration::ZERO,
                );
                aggregate.absorb_landed_report(&report);
                self.record_auto_cleanup_report(&aggregate)?;
                self.defer_session_retirement_request_for(
                    request_generation,
                    "session_retirement_process_table_denied",
                    SESSION_RETIREMENT_LOCK_BUSY_RETRY_MS,
                )?;
                drop(pass_lock);
                return Ok(());
            }
            aggregate.enabled = report.enabled;
            aggregate.config_error = report.config_error.clone();
            aggregate.evaluated_at_ms = report.evaluated_at_ms;
            aggregate.sessions_retired = aggregate
                .sessions_retired
                .saturating_add(report.sessions_retired);
            aggregate.absorb_landed_report(&report);
            let pagination_reasons = report
                .retirement_deferred_reasons
                .iter()
                .filter(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                })
                .count();
            aggregate.deferred = aggregate
                .deferred
                .saturating_add(report.deferred.saturating_sub(pagination_reasons));
            // A pass that ran out of time after judging or closing sessions
            // continues in the next pass of this run, as a paged lap does;
            // it used to end the run and wait for the next request, so each
            // run judged one pass's worth of sessions.
            let deadline_after_progress = (report.landed_sessions_examined > 0
                || report.sessions_retired > 0
                || report.abandonment_sessions_examined > 0)
                && report.retirement_deferred_reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::DeadlineExceeded { .. }
                    )
                });
            if deadline_after_progress {
                crate::phase_telemetry::add(
                    "session_retirement_continued_after_deadline",
                    Duration::ZERO,
                );
            }
            let has_more_sessions = deadline_after_progress
                || report.retirement_deferred_reasons.iter().any(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                });
            continuation_reason = report
                .retirement_deferred_reasons
                .iter()
                .find(|reason| {
                    matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                })
                .cloned();
            has_unresolved_retirement_reasons |=
                report.retirement_deferred_reasons.iter().any(|reason| {
                    !matches!(
                        reason,
                        SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                    )
                });
            aggregate.retirement_deferred_reasons.extend(
                report
                    .retirement_deferred_reasons
                    .into_iter()
                    .filter(|reason| {
                        !matches!(
                            reason,
                            SessionRetirementDeferredReason::MoreSessionsRemain { .. }
                        )
                    }),
            );
            if has_more_sessions {
                drop(pass_lock);
                continue;
            }
            self.record_auto_cleanup_report(&aggregate)?;
            if !has_unresolved_retirement_reasons {
                self.complete_session_retirement_request(request_generation)?;
                self.write_artifact_sweep_worker_status(&format!(
                    "session_retirement_complete passes={passes} retired={}",
                    aggregate.sessions_retired
                ))?;
            } else {
                self.defer_session_retirement_request(
                    request_generation,
                    &format!("session_retirement_deferred passes={passes}"),
                )?;
            }
            drop(pass_lock);
            return Ok(());
        }
    }
}
