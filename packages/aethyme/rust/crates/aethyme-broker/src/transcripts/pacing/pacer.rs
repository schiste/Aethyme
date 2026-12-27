//! Holding reads and writes to a byte rate.

use super::*;

impl Pacer {
    pub fn new(rate: Option<u64>) -> Self {
        Self {
            rate,
            window_started: Instant::now(),
            window_bytes: 0,
            slept: Duration::ZERO,
        }
    }

    /// Change the rate; the accounting window restarts so a change never
    /// owes or forgives earlier bytes.
    pub fn set_rate(&mut self, rate: Option<u64>) {
        if rate != self.rate {
            self.rate = rate;
            self.window_started = Instant::now();
            self.window_bytes = 0;
        }
    }

    pub fn rate(&self) -> Option<u64> {
        self.rate
    }

    /// Account for `bytes` just read, sleeping when ahead of the rate.
    pub fn consume(&mut self, bytes: u64) {
        let Some(rate) = self.rate.filter(|rate| *rate > 0) else {
            return;
        };
        self.window_bytes = self.window_bytes.saturating_add(bytes);
        let due = Duration::from_secs_f64(self.window_bytes as f64 / rate as f64);
        let elapsed = self.window_started.elapsed();
        if due > elapsed {
            let wait = due - elapsed;
            std::thread::sleep(wait);
            self.slept += wait;
        }
    }
}
