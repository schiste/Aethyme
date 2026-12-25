//! Whether a phase may go on, and what it noted.

use super::*;

impl Phase {
    /// Whether the phase may go on: no stop for failures, time left, and
    /// moves left under the cap. Marks it stopped otherwise.
    pub(super) fn may_start(&mut self, report: &mut ScratchRetireReport) -> bool {
        if self.failures_in_a_row >= MOVE_FAILURES_BEFORE_STOP {
            report.stopped_after_failures = true;
            self.stopped = true;
            return false;
        }
        if Instant::now() >= self.deadline || self.attempted >= moves_per_phase() {
            report.more_remaining = true;
            self.stopped = true;
            return false;
        }
        true
    }

    /// [`Self::may_start`], counting one more move attempted when so.
    pub(super) fn may_continue(&mut self, report: &mut ScratchRetireReport) -> bool {
        let go_on = self.may_start(report);
        if go_on {
            self.attempted += 1;
        }
        go_on
    }

    /// The outcome of one item: a failed move counts toward the stop rule
    /// (one whose cause affects the whole process, `stop_now`, stops the
    /// phase at once); anything else resets it.
    pub(super) fn note(
        &mut self,
        failure: Option<MoveFailure>,
        stop_now: bool,
        stop_counter: &'static str,
    ) {
        let before = self.failures_in_a_row;
        self.failures_in_a_row = match failure {
            Some(_) if stop_now => MOVE_FAILURES_BEFORE_STOP,
            Some(_) => self.failures_in_a_row + 1,
            None => 0,
        };
        if before < MOVE_FAILURES_BEFORE_STOP && self.failures_in_a_row >= MOVE_FAILURES_BEFORE_STOP
        {
            crate::phase_telemetry::add(stop_counter, Duration::ZERO);
        }
    }

    /// The cursor to store: where it stopped (`previous` when it judged
    /// nothing), or nothing once it went round.
    pub(super) fn cursor(&self, previous: Option<String>) -> Option<String> {
        if self.stopped {
            self.last_done.clone().or(previous)
        } else {
            None
        }
    }
}
