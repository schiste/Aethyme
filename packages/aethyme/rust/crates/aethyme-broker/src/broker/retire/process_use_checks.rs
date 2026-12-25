//! The one open-file observation a run takes.

use super::*;

impl RetireRun {
    /// The run's open-file observation, taken on first use within
    /// [`RETIRE_PROCESS_USE_BUDGET`] (never past the run's deadline).
    pub(in super::super) fn process_use(
        &mut self,
    ) -> Result<std::rc::Rc<crate::reclaim::OpenFileSnapshot>, String> {
        if self.process_use.is_none() {
            let budget = self
                .deadline
                .saturating_duration_since(Instant::now())
                .min(RETIRE_PROCESS_USE_BUDGET);
            let started = Instant::now();
            let mut observed = crate::session_holder::retirement_run_process_use_snapshot(budget);
            let elapsed = started.elapsed();
            crate::phase_telemetry::add("checkout_retirement_process_snapshot", elapsed);
            if matches!(
                observed,
                crate::reclaim::OpenFileSnapshot::Incomplete { .. }
            ) {
                match process_use_failure(elapsed, budget) {
                    // `lsof` ran out of time (on the busiest repository, 10.4
                    // to 10.9 s against 10 s under a load of 24 to 74, while
                    // the same run's later observations took 1.7 to 4.7 s):
                    // one retry with a longer limit, when the run has room,
                    // instead of a lap that judges nothing.
                    ProcessUseFailure::TimedOut => {
                        let retry_budget = self
                            .deadline
                            .saturating_duration_since(Instant::now())
                            .min(RETIRE_PROCESS_USE_RETRY_LIMIT);
                        if retry_budget > RETIRE_PROCESS_USE_BUDGET {
                            crate::phase_telemetry::add(
                                "checkout_retirement_process_snapshot_retried",
                                std::time::Duration::ZERO,
                            );
                            let retry_started = Instant::now();
                            observed =
                                crate::session_holder::retirement_run_process_use_snapshot_with_limit(
                                    retry_budget,
                                    RETIRE_PROCESS_USE_RETRY_LIMIT,
                                );
                            crate::phase_telemetry::add(
                                "checkout_retirement_process_snapshot_retry",
                                retry_started.elapsed(),
                            );
                            if matches!(observed, crate::reclaim::OpenFileSnapshot::Complete(_)) {
                                crate::phase_telemetry::add(
                                    "checkout_retirement_process_snapshot_retry_recovered",
                                    std::time::Duration::ZERO,
                                );
                            }
                        }
                    }
                    // Refused at once (a sandboxed caller's worker): no retry
                    // can see more; the run stops at the first checkout that
                    // needs it, and the lane is left to an unsandboxed runner.
                    ProcessUseFailure::Refused => {
                        crate::phase_telemetry::add(
                            "checkout_retirement_process_listing_refused",
                            std::time::Duration::ZERO,
                        );
                    }
                }
            }
            self.process_use_taken_at = Some(Instant::now());
            self.process_use = Some(match observed {
                crate::reclaim::OpenFileSnapshot::Incomplete { reason, .. } => {
                    crate::phase_telemetry::add(
                        "checkout_retirement_process_snapshot_unavailable",
                        std::time::Duration::ZERO,
                    );
                    Err(reason)
                }
                complete => Ok(std::rc::Rc::new(complete)),
            });
        }
        self.process_use
            .clone()
            .unwrap_or_else(|| Err("process use was not observed".into()))
    }
}
