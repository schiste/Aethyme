//! The rate a drain runs at.

use super::*;

impl DrainPacer {
    pub(crate) fn ceiling(&self) -> Option<u32> {
        self.ceiling
    }

    /// The rate the current pace allows, held to the configured ceiling;
    /// `None` when unpaced.
    pub(crate) fn unlinks_per_second(&self) -> Option<u32> {
        self.pace
            .unlinks_per_second()
            .or(self.unpaced_cap)
            .map(|rate| self.ceiling.map_or(rate, |ceiling| rate.min(ceiling)))
            .map(|rate| (rate / self.share.running()).max(1))
    }

    pub(super) fn resample(&mut self) -> DeleterPace {
        if let Some(need) = self.need {
            let host = (self.sample)();
            self.memory_critical = host.memory_critical;
            self.pace = DeleterPace::for_need(need, host);
        }
        self.pace
    }
}
