//! Spacing inline sweeps.

use super::*;

impl Broker {
    /// Whether the millisecond stamp under `key` is set and younger than
    /// `window_ms`.
    pub(in super::super) fn meta_stamp_within(
        &mut self,
        key: &str,
        now: i64,
        window_ms: i64,
    ) -> Result<bool, BrokerOpError> {
        Ok(self
            .artifact_sweep_meta_get(key)?
            .and_then(|value| value.parse::<i64>().ok())
            .is_some_and(|last| last > 0 && now.saturating_sub(last) < window_ms))
    }

    pub(in super::super) fn inline_artifact_sweep_is_spaced(
        &mut self,
        policy: &RetentionPolicy,
        now: i64,
        urgency: crate::disk_headroom::SweepUrgency,
    ) -> Result<bool, BrokerOpError> {
        let divisor = urgency.interval_divisor().max(1);
        let interval_ms = i64::from(policy.artifact_sweep_interval_hours) * 3_600_000 / divisor;
        let spacing_ms = INLINE_PARTIAL_PASS_SPACING_MS / divisor;
        Ok(
            self.meta_stamp_within(ARTIFACT_SWEEP_STAMP_KEY, now, interval_ms)?
                || self.meta_stamp_within(ARTIFACT_SWEEP_PROGRESS_KEY, now, spacing_ms)?,
        )
    }

    pub(in super::super) fn sweep_artifacts_on_open(
        &mut self,
        policy: &RetentionPolicy,
    ) -> Result<(), BrokerOpError> {
        // Pressure uses the shortest cadence. A stamp still within that
        // window spaces out the foreground pass at any current headroom.
        // Recovery and worker admission run independently of this check.
        if policy.artifact_sweep_budget_ms != 0
            && self.inline_artifact_sweep_is_spaced(
                policy,
                now_ms(),
                crate::disk_headroom::SweepUrgency::Pressured,
            )?
        {
            crate::phase_telemetry::add("open_gc_inline_cadence_skip", Duration::ZERO);
            return Ok(());
        }
        self.sweep_artifacts_autonomously(policy, ArtifactSweepScope::Inline)?;
        Ok(())
    }
}
