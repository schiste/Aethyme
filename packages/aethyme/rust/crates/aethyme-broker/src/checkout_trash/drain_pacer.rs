//! Building the pacer of one drain.

use super::*;

/// The pace of one drain: fixed, or following the host's pressure for a
/// need, read again every [`DELETER_PACE_RESAMPLE_EVERY`] while paced.
pub(crate) struct DrainPacer {
    pub(super) need: Option<DrainNeed>,
    pub(super) sample: fn() -> HostPressure,
    pub(super) pace: DeleterPace,
    /// `[cleanup] unattended_unlinks_per_second` when the repository sets
    /// it explicitly: the ceiling of every paced mode (never of unpaced).
    pub(super) ceiling: Option<u32>,
    /// This drain's part of the rate among the threads still deleting.
    pub(super) share: RateShare,
    /// The rate the unpaced mode (below the headroom) is held to: set in a
    /// process that raised its own disk I/O priority, where the OS throttle
    /// no longer bounds it.
    pub(super) unpaced_cap: Option<u32>,
    /// Stop the drain, resumably, as soon as a reading shows critical
    /// memory pressure (the continuing catch-up lane), instead of going on
    /// at the floor.
    pub(super) yield_on_memory_critical: bool,
    /// The last reading showed critical memory pressure.
    pub(super) memory_critical: bool,
}

impl DrainPacer {
    /// Always `pace`.
    #[cfg(test)]
    pub(crate) fn fixed(pace: DeleterPace) -> Self {
        Self {
            need: None,
            sample: HostPressure::default,
            pace,
            ceiling: None,
            share: RateShare::whole(),
            unpaced_cap: None,
            yield_on_memory_critical: false,
            memory_critical: false,
        }
    }

    /// The pace for `need`, from `sample` now and again during the drain.
    pub(crate) fn for_need(need: DrainNeed, sample: fn() -> HostPressure) -> Self {
        let host = sample();
        Self {
            need: Some(need),
            sample,
            pace: DeleterPace::for_need(need, host),
            ceiling: None,
            share: RateShare::whole(),
            unpaced_cap: PRIORITY_RAISED
                .load(Ordering::Relaxed)
                .then_some(DELETER_CATCHUP_UNLINKS_PER_SECOND),
            yield_on_memory_critical: false,
            memory_critical: host.memory_critical,
        }
    }

    /// Hold the unpaced mode to `cap` unlinks a second (and the configured
    /// ceiling); `None` leaves it unpaced.
    #[cfg(test)]
    pub(crate) fn with_unpaced_cap(mut self, cap: Option<u32>) -> Self {
        self.unpaced_cap = cap;
        self
    }

    /// Pace one of several deleter threads at its `share` of the rate, so
    /// the threads together stay within it.
    pub(super) fn with_share(mut self, share: RateShare) -> Self {
        self.share = share;
        self
    }

    /// Stop at the first reading of critical memory pressure instead of
    /// slowing to the floor.
    pub(crate) fn yielding_on_memory_critical(mut self) -> Self {
        self.yield_on_memory_critical = true;
        self
    }
}
