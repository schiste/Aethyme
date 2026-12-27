//! Totals that may be incomplete.

use super::*;

impl MeasuredTotal {
    pub fn complete(&self) -> bool {
        self.unmeasured == 0
    }

    pub fn add_measured(&mut self, bytes: u64, measured_at_ms: i64) {
        self.bytes = self.bytes.saturating_add(bytes);
        self.measured += 1;
        self.oldest_measured_at_ms = Some(match self.oldest_measured_at_ms {
            Some(oldest) => oldest.min(measured_at_ms),
            None => measured_at_ms,
        });
    }

    /// Count a directory whose size nobody knows. Deliberately adds no bytes:
    /// guessing here is what turns a floor into a wrong measurement.
    pub fn add_unmeasured(&mut self) {
        self.unmeasured += 1;
    }
}
