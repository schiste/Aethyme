//! Pacing and yielding during a drain.

use super::*;

impl DrainPacer {
    /// Whether the drain must stop now for memory pressure.
    pub(super) fn must_yield(&self) -> bool {
        self.yield_on_memory_critical && self.memory_critical
    }

    /// Hold every paced mode at or below `ceiling` unlinks a second (a
    /// configured rate; `None` leaves the paces as they are).
    pub(crate) fn with_ceiling(mut self, ceiling: Option<u32>) -> Self {
        self.ceiling = ceiling.filter(|rate| *rate > 0);
        self
    }

    pub(crate) fn pace(&self) -> DeleterPace {
        self.pace
    }

    pub(crate) fn need(&self) -> Option<DrainNeed> {
        self.need
    }
}
