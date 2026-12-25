//! The state of one phase of a pass.

use super::*;

impl Phase {
    pub(super) fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            attempted: 0,
            failures_in_a_row: 0,
            stopped: false,
            last_done: None,
        }
    }

    /// The end of one record's visit in the finished-runs phase: a visit
    /// that ended on a failed move counts toward the stop rule, any other
    /// resets it.
    pub(super) fn note_record(&mut self, ended_failing: bool, stop_counter: &'static str) {
        let before = self.failures_in_a_row;
        self.failures_in_a_row = if ended_failing {
            self.failures_in_a_row + 1
        } else {
            0
        };
        if before < MOVE_FAILURES_BEFORE_STOP && self.failures_in_a_row >= MOVE_FAILURES_BEFORE_STOP
        {
            crate::phase_telemetry::add(stop_counter, Duration::ZERO);
        }
    }

    /// A systemic failure: the phase stops at once.
    pub(super) fn stop_systemic(
        &mut self,
        report: &mut ScratchRetireReport,
        stop_counter: &'static str,
    ) {
        if self.failures_in_a_row < MOVE_FAILURES_BEFORE_STOP {
            crate::phase_telemetry::add(stop_counter, Duration::ZERO);
        }
        self.failures_in_a_row = MOVE_FAILURES_BEFORE_STOP;
        report.stopped_after_failures = true;
        self.stopped = true;
    }
}
