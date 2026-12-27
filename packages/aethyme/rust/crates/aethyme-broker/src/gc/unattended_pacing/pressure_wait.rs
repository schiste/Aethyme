//! Waiting out pressure and reporting the pacer.

use super::*;

impl UnattendedPacer {
    /// Wait while a signal reports pressure. Critical memory pressure pauses
    /// until it clears, or until the run's memory pause budget or the
    /// deadline is spent ([`PressureVerdict::MemoryBackoff`]). Memory
    /// pressure at the warning level, and load (or Linux I/O pressure), wait
    /// at most `load_wait` together in this call, never past the deadline,
    /// and then proceed ([`PressureVerdict::MemoryWarningThrottled`] when
    /// the last reading was a memory warning, otherwise
    /// [`PressureVerdict::LoadThrottled`]); these waits never spend the
    /// memory pause budget. The host deleter slot is given back before any
    /// of these waits, unless a lane pins it.
    pub(super) fn wait_out_pressure(
        &mut self,
        deadline: Option<Instant>,
        load_wait: Duration,
    ) -> PressureVerdict {
        // One bounded throttle wait per call, shared by a memory warning and
        // load, so a reading that flickers between them never waits longer.
        let mut load_waited = Duration::ZERO;
        loop {
            let sample = self.pressure.sample();
            let now = self.clock.now();
            if sample.memory_elevated == Some(true) {
                let budget = MAX_PRESSURE_PAUSE_PER_RUN.saturating_sub(self.memory_paused);
                let step = cap_to_deadline(PRESSURE_POLL.min(budget), now, deadline);
                if step.is_zero() {
                    return PressureVerdict::MemoryBackoff;
                }
                self.release_host_slot();
                self.sleep_noting_slot(step);
                self.memory_paused += step;
                continue;
            }
            if sample.memory_warning == Some(true) {
                let left = load_wait.saturating_sub(load_waited);
                let step = cap_to_deadline(PRESSURE_POLL.min(left), now, deadline);
                if step.is_zero() {
                    self.summary.memory_warning_throttled =
                        self.summary.memory_warning_throttled.saturating_add(1);
                    return PressureVerdict::MemoryWarningThrottled;
                }
                self.release_host_slot();
                self.sleep_noting_slot(step);
                self.memory_warning_paused += step;
                load_waited += step;
                continue;
            }
            if sample.load_elevated == Some(true) {
                let left = load_wait.saturating_sub(load_waited);
                let step = cap_to_deadline(PRESSURE_POLL.min(left), now, deadline);
                if step.is_zero() {
                    self.summary.load_throttled = self.summary.load_throttled.saturating_add(1);
                    return PressureVerdict::LoadThrottled;
                }
                self.release_host_slot();
                self.sleep_noting_slot(step);
                self.load_paused += step;
                load_waited += step;
                continue;
            }
            return PressureVerdict::Clear;
        }
    }

    pub(super) fn summary(&self, at_ms: i64) -> UnattendedPacingSummary {
        let elapsed = self
            .clock
            .now()
            .saturating_duration_since(self.installed_at);
        let elapsed_ms = duration_ms(elapsed);
        let removal_rate_per_second = self
            .summary
            .entries_removed
            .saturating_mul(1_000)
            .checked_div(elapsed_ms)
            .unwrap_or(0);
        // A hold still running counts up to now.
        let held = self.host_slot_held.saturating_add(
            self.host_slot
                .as_ref()
                .map_or(Duration::ZERO, |(_, since)| {
                    self.clock.now().saturating_duration_since(*since)
                }),
        );
        UnattendedPacingSummary {
            at_ms,
            elapsed_ms,
            removal_rate_per_second,
            limiter_sleep_ms: duration_ms(self.limiter_slept),
            scan_limiter_sleep_ms: duration_ms(self.scan_limiter_slept),
            memory_pause_ms: duration_ms(self.memory_paused),
            memory_warning_pause_ms: duration_ms(self.memory_warning_paused),
            load_pause_ms: duration_ms(self.load_paused),
            host_lock_wait_ms: duration_ms(self.host_lock_waited),
            host_slot_held_ms: duration_ms(held),
            host_slot_deleting_ms: duration_ms(held.saturating_sub(self.host_slot_slept)),
            judge_permit_wait_ms: duration_ms(self.judge_permit_waited),
            ..self.summary.clone()
        }
    }
}

pub(super) fn cap_to_deadline(
    duration: Duration,
    now: Instant,
    deadline: Option<Instant>,
) -> Duration {
    deadline.map_or(duration, |deadline| {
        duration.min(deadline.saturating_duration_since(now))
    })
}

pub(super) fn duration_ms(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
