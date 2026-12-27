//! The sweep cursor, laps and resting.

use super::*;

impl Broker {
    pub(in super::super) fn artifact_sweep_cursor(&mut self) -> Result<i64, BrokerOpError> {
        Ok(self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0))
    }

    /// Follow the worker's lap over the closed sessions across passes and
    /// runs (one pass rarely covers all of them). Returns whether this pass
    /// ended a whole lap that reclaimed nothing; the lane then rests for
    /// [`ARTIFACT_SWEEP_EMPTY_LAP_REST_MS`]. Any reclaimed entry, or a lap
    /// that completed, starts the count again, and so does a removal that was
    /// only put off ([`ARTIFACT_SWEEP_POSTPONED_REASONS`]) and a recovery
    /// request newer than `requested_before`, read before the pass: a closing
    /// session finds the GC lock held exactly while a pass runs.
    pub(in super::super) fn note_artifact_sweep_lap(
        &mut self,
        outcome: &ArtifactSweepOutcome,
        pass_entries_reclaimed: usize,
        cursor_before: i64,
        requested_before: Option<&str>,
    ) -> Result<bool, BrokerOpError> {
        let stored = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_EMPTY_LAP_KEY)?
            .filter(|value| !value.is_empty());
        let postponed = ARTIFACT_SWEEP_POSTPONED_REASONS
            .iter()
            .any(|reason| outcome.blockers.by_reason.contains_key(*reason));
        let requested = self.artifact_sweep_requested_since(requested_before)?;
        if pass_entries_reclaimed > 0 || outcome.complete || postponed || requested {
            if postponed {
                crate::phase_telemetry::add(
                    "artifact_worker_cache_lap_restarted_postponed",
                    Duration::ZERO,
                );
            }
            if requested {
                crate::phase_telemetry::add(
                    "artifact_worker_cache_lap_restarted_requested",
                    Duration::ZERO,
                );
            }
            if stored.is_some() {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
            }
            return Ok(false);
        }
        let lap = stored.as_deref().and_then(|value| {
            let mut fields = value.split(':');
            let start = fields.next()?.parse::<i64>().ok()?;
            let wrapped = fields.next()? == "1";
            Some(((start, wrapped), fields.next()?.parse::<i64>().ok()?))
        });
        let cursor_after = self.artifact_sweep_cursor()?;
        // Broker opens move the cursor on between worker passes.
        let (lap, whole_between) = match lap {
            Some((lap, last)) => empty_lap_step(lap, last, cursor_before),
            None => ((cursor_before, false), false),
        };
        let ((start, wrapped), whole) = empty_lap_step(lap, cursor_before, cursor_after);
        if !(whole || whole_between || outcome.lap_exhausted) {
            let next = format!("{start}:{}:{cursor_after}", u8::from(wrapped));
            if stored.as_deref() != Some(next.as_str()) {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, &next)?;
            }
            return Ok(false);
        }
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
        let until = now_ms().saturating_add(ARTIFACT_SWEEP_EMPTY_LAP_REST_MS);
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, &until.to_string())?;
        // A request writes its generation before it ends the rest, so one that
        // raced the write above is seen here.
        if self.artifact_sweep_requested_since(requested_before)? {
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, "")?;
            return Ok(false);
        }
        crate::phase_telemetry::add("artifact_worker_cache_empty_lap_rest", Duration::ZERO);
        Ok(true)
    }

    /// Whether a recovery request came in after `before` was read.
    pub(in super::super) fn artifact_sweep_requested_since(
        &mut self,
        before: Option<&str>,
    ) -> Result<bool, BrokerOpError> {
        let now = self.artifact_sweep_meta_get(ARTIFACT_SWEEP_RECOVERY_REQUESTED_KEY)?;
        Ok(now.as_deref() != before)
    }

    /// Whether the worker's cache lane still rests after an empty lap. Free
    /// space below the sweep headroom ends the rest. Otherwise the lane's
    /// retry time is set, so broker opens sample free space at most once per
    /// [`ARTIFACT_SWEEP_WORKER_RETRY_MS`], not on every command.
    pub(in super::super) fn artifact_sweep_worker_resting(
        &mut self,
        now: i64,
    ) -> Result<bool, BrokerOpError> {
        let until = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_REST_UNTIL_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        // A stamp further away than one rest was written under another clock.
        if until <= now || until > now.saturating_add(ARTIFACT_SWEEP_EMPTY_LAP_REST_MS) {
            return Ok(false);
        }
        let _span = crate::phase_telemetry::span("artifact_worker_cache_rest_check");
        let policy = load_retention_policy(self.main_root())?;
        let (_, urgency) = self.artifact_sweep_budget(&policy, ArtifactSweepScope::Inline);
        if urgency == crate::disk_headroom::SweepUrgency::Pressured {
            crate::phase_telemetry::add(
                "artifact_worker_cache_rest_ended_by_pressure",
                Duration::ZERO,
            );
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_REST_UNTIL_KEY, "")?;
            return Ok(false);
        }
        crate::phase_telemetry::add("artifact_worker_cache_resting", Duration::ZERO);
        let retry_after = until.min(now.saturating_add(ARTIFACT_SWEEP_WORKER_RETRY_MS));
        self.artifact_sweep_meta_set(ARTIFACT_SWEEP_RETRY_AFTER_KEY, &retry_after.to_string())?;
        Ok(true)
    }
}
