//! The clock the pacer sleeps on.

use super::*;

/// Time source for the limiter; tests inject a fake one.
pub(crate) trait PacingClock {
    fn now(&self) -> Instant;
    fn sleep(&mut self, duration: Duration);
}

pub(crate) struct SystemClock;

impl PacingClock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
