//! The time window of a report.

use super::*;

impl Window {
    /// The `days` days ending at `now_ms`, floored at one day.
    ///
    /// A zero-day window is floored rather than left empty: an empty window
    /// would divide every rate by a clamped denominator and report an
    /// infinite sessions-per-day, and "all history" is expressed by passing no
    /// window at all rather than by a window of no length.
    pub fn from_last_days(now_ms: i64, days: i64) -> Option<Self> {
        let days = days.max(1);
        Some(Self {
            from_ms: now_ms.saturating_sub(days.saturating_mul(86_400_000)),
            until_ms: now_ms,
        })
    }

    pub fn days(&self) -> f64 {
        let span = self.until_ms.saturating_sub(self.from_ms).max(1) as f64;
        span / 86_400_000.0
    }

    /// Whether `ts` falls inside the window. A `None` window admits
    /// everything, which is what makes it optional rather than unbounded.
    pub fn contains(&self, ts: i64) -> bool {
        ts >= self.from_ms && ts <= self.until_ms
    }
}
