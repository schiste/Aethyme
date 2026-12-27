//! Counting outcomes and idle time.

use super::*;

impl OutcomeCounts {
    pub fn record(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Landed => self.landed += 1,
            Outcome::Rejected => self.rejected += 1,
            Outcome::Superseded => self.superseded += 1,
            Outcome::Conflicted => self.conflicted += 1,
            Outcome::Unsubmitted => self.unsubmitted += 1,
            Outcome::InFlight => self.in_flight += 1,
        }
    }

    pub fn total(&self) -> u64 {
        self.landed
            + self.rejected
            + self.superseded
            + self.conflicted
            + self.unsubmitted
            + self.in_flight
    }
}

impl SessionSummary {
    /// Idle time, only when both sides of the subtraction are known.
    ///
    /// Refuses to guess: wall-clock without active time is not idle time, it is
    /// a wall-clock figure of unknown composition, and reporting the
    /// difference would invent an activity history for every session recorded
    /// before the table existed.
    pub fn idle_ms(&self) -> Option<i64> {
        match (self.wall_clock_ms, self.active_ms) {
            (Some(wall_clock), Some(active)) => Some((wall_clock - active).max(0)),
            _ => None,
        }
    }
}
