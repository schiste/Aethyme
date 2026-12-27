//! A rate over a window with bounded debt.

use super::*;

/// The most a limiter may fall behind its rate (a stall of the volume, a
/// slow directory) and catch up without sleeping: the rate is a ceiling
/// over any interval longer than this, never an average that a stall
/// banks for a later burst.
pub(super) const DELETER_MAX_RATE_DEBT: Duration = Duration::from_millis(250);

/// The least a limiter sleeps once ahead, so pacing costs no syscall per
/// unlink.
pub(super) const DELETER_MIN_SLEEP: Duration = Duration::from_millis(5);

/// The rate window of one limiter, on an explicit clock.
#[derive(Debug, Clone, Copy)]
pub(super) struct RateWindow {
    pub(super) per_second: Option<u32>,
    pub(super) started: Instant,
    pub(super) unlinks: u64,
}

impl RateWindow {
    pub(super) fn new(per_second: Option<u32>, now: Instant) -> Self {
        Self {
            per_second,
            started: now,
            unlinks: 0,
        }
    }

    /// Count one unlink at `now` and return how long to sleep before it.
    /// A window more than [`DELETER_MAX_RATE_DEBT`] behind its rate moves
    /// its start forward, so what a stall left undone is never issued in
    /// one burst.
    pub(super) fn admit(&mut self, now: Instant) -> Option<Duration> {
        self.unlinks = self.unlinks.saturating_add(1);
        let per_second = self.per_second.filter(|rate| *rate > 0)?;
        let due = Duration::from_secs_f64(self.unlinks as f64 / f64::from(per_second));
        let elapsed = now.saturating_duration_since(self.started);
        if let Some(ahead) = due.checked_sub(elapsed) {
            return (ahead >= DELETER_MIN_SLEEP).then_some(ahead);
        }
        let behind = elapsed - due;
        if let Some(forgiven) = behind.checked_sub(DELETER_MAX_RATE_DEBT) {
            self.started += forgiven;
        }
        None
    }
}
