//! Holding unlinks to the rate.

use super::*;

/// Holds unlinks to a rate by sleeping only when ahead of it, re-reading
/// the drain's pace every [`DELETER_PACE_RESAMPLE_EVERY`].
pub(super) struct UnlinkLimiter<'a> {
    pub(super) pacer: &'a mut DrainPacer,
    pub(super) window: RateWindow,
    pub(super) sampled: Instant,
    pub(super) pace_changes: u64,
    /// Threads sharing the rate when the window was last set.
    pub(super) running: u32,
}

impl<'a> UnlinkLimiter<'a> {
    pub(super) fn new(pacer: &'a mut DrainPacer) -> Self {
        let now = Instant::now();
        Self {
            running: pacer.share.running(),
            window: RateWindow::new(pacer.unlinks_per_second(), now),
            pacer,
            sampled: now,
            pace_changes: 0,
        }
    }

    /// Start the rate window again (a new entry): time spent between
    /// entries never buys a burst.
    pub(super) fn restart(&mut self) {
        self.window = RateWindow::new(self.window.per_second, Instant::now());
    }

    /// Pace one unlink; `false` when the drain must stop now for memory
    /// pressure (only a yielding pacer asks that).
    pub(super) fn before_unlink(&mut self) -> bool {
        let running = self.pacer.share.running();
        if running != self.running {
            // Another thread finished: its part of the rate is shared out.
            // Not a pace change, which only the host's pressure makes.
            self.running = running;
            self.window = RateWindow::new(self.pacer.unlinks_per_second(), Instant::now());
        }
        if self.sampled.elapsed() >= DELETER_PACE_RESAMPLE_EVERY {
            self.sampled = Instant::now();
            self.pacer.resample();
            let per_second = self.pacer.unlinks_per_second();
            if per_second != self.window.per_second {
                self.window = RateWindow::new(per_second, Instant::now());
                self.pace_changes = self.pace_changes.saturating_add(1);
            }
        }
        if self.pacer.must_yield() {
            return false;
        }
        if let Some(ahead) = self.window.admit(Instant::now()) {
            std::thread::sleep(ahead);
        }
        true
    }
}
