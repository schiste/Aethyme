//! The sweep recovery loop.

use super::*;

impl Broker {
    /// The durable worker loop is separated from the installed-runtime gate
    /// so child-process tests can drive its real generation/cursor behavior
    /// with the test harness binary. Production always calls it through
    /// `run_artifact_sweep_recovery_worker` after runtime validation.
    pub(in super::super) fn run_artifact_sweep_recovery_worker_loop(
        &mut self,
        policy: &RetentionPolicy,
        mut request_generation: i64,
        max_passes: Option<usize>,
        max_duration: Option<Duration>,
        mut sweep_pass: impl FnMut(
            &mut Self,
            &RetentionPolicy,
            Option<Duration>,
        ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError>,
    ) -> Result<(), BrokerOpError> {
        let started_at = Instant::now();
        let mut passes = 0usize;
        let mut no_progress_passes = 0usize;
        let mut entries_reclaimed = 0usize;
        loop {
            if passes > 0 && coordination::should_yield(started_at.elapsed()) {
                coordination::note("yield_after_pass");
                self.write_artifact_sweep_worker_status("yield_to_waiting_repository")?;
                return Ok(());
            }
            let remaining = max_duration.map(|limit| limit.saturating_sub(started_at.elapsed()));
            if remaining.is_some_and(|remaining| remaining.is_zero()) {
                self.defer_artifact_sweep_worker(&format!(
                    "time_limit passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            passes = passes.saturating_add(1);
            let cursor_before = self.artifact_sweep_cursor()?;
            let requested_before =
                self.artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?;
            let (outcome, pass_entries_reclaimed) = match sweep_pass(self, policy, remaining) {
                Ok(outcome) => outcome,
                Err(error) => {
                    self.defer_artifact_sweep_worker(&format!("sweep_failed: {error}"))?;
                    return Ok(());
                }
            };
            entries_reclaimed = entries_reclaimed.saturating_add(pass_entries_reclaimed);
            if self.note_artifact_sweep_lap(
                &outcome,
                pass_entries_reclaimed,
                cursor_before,
                requested_before.as_deref(),
            )? {
                self.defer_artifact_sweep_worker(&format!(
                    "empty_lap_rest passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if max_duration.is_some_and(|limit| started_at.elapsed() >= limit) {
                self.defer_artifact_sweep_worker(&format!(
                    "time_limit passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if outcome.complete {
                // A request that arrived during this lap, such as build output
                // a finish could not reclaim while this worker held the GC
                // lock, may name a session this lap's pages never reached:
                // they stop at the newest session seen when the lap began.
                // Lap again for it now instead of leaving it to a later open.
                let latest_generation = self
                    .artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or(0);
                if latest_generation > request_generation
                    && max_passes.is_none_or(|limit| passes < limit)
                {
                    request_generation = latest_generation;
                    no_progress_passes = 0;
                    continue;
                }
                // Preserve request history and advance only the generation
                // this pass actually covered. A pressure refusal arriving
                // between this write and the next open remains pending.
                self.artifact_sweep_meta_set(
                    ARTIFACT_SWEEP_RECOVERY_COMPLETED_KEY,
                    &request_generation.to_string(),
                )?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, "")?;
                self.write_artifact_sweep_worker_status(&format!(
                    "complete passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if max_passes.is_some_and(|limit| passes >= limit) {
                // Keep the request and cursor pending for a later normal open
                // after bounded positive work. A test can set a smaller limit
                // to exercise process restart at this same checkpoint.
                self.defer_artifact_sweep_worker(&format!(
                    "pass_limit passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if pass_entries_reclaimed == 0 && outcome.lap_exhausted {
                // Every session was examined and nothing was unlinked: the
                // rest is queued or blocked work that only time or a new
                // request changes. A second pass would walk the same
                // sessions for the same result; wait for the retry time.
                crate::phase_telemetry::add(
                    "artifact_worker_cache_pass_lap_exhausted_stop",
                    Duration::ZERO,
                );
                self.defer_artifact_sweep_worker(&format!(
                    "lap_exhausted_no_progress passes={passes} entries={entries_reclaimed}"
                ))?;
                return Ok(());
            }
            if pass_entries_reclaimed == 0 {
                no_progress_passes = no_progress_passes.saturating_add(1);
                if no_progress_passes >= ARTIFACT_SWEEP_WORKER_NO_PROGRESS_PASSES {
                    self.defer_artifact_sweep_worker(&format!(
                        "no_progress passes={passes} entries={entries_reclaimed}"
                    ))?;
                    return Ok(());
                }
                let sleep = Duration::from_millis(1_000);
                let remaining = max_duration
                    .map(|limit| limit.saturating_sub(started_at.elapsed()))
                    .unwrap_or(sleep);
                std::thread::sleep(sleep.min(remaining));
            } else {
                no_progress_passes = 0;
            }
        }
    }
}
