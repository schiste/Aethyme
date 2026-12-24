//! Summarising durations.

use super::*;

impl DurationSummary {
    /// Fold one observation in. Negative values are treated as zero: a clock
    /// that went backwards would otherwise subtract time worked.
    pub fn push(&mut self, value_ms: i64) {
        let value = value_ms.max(0);
        self.count += 1;
        self.total_ms = self.total_ms.saturating_add(value);
        self.max_ms = Some(self.max_ms.map_or(value, |max| max.max(value)));
    }

    /// Fill `mean_ms` and, at or above [`DISTRIBUTION_FLOOR`] samples, the
    /// percentiles. `values` must be the same observations that were pushed.
    pub fn finish(&mut self, mut values: Vec<i64>) {
        self.mean_ms = (self.count > 0).then(|| self.total_ms / self.count as i64);
        if values.len() < DISTRIBUTION_FLOOR {
            return;
        }
        for value in &mut values {
            *value = (*value).max(0);
        }
        values.sort_unstable();
        self.p50_ms = Some(nearest_rank(&values, 50));
        self.p95_ms = Some(nearest_rank(&values, 95));
    }

    /// Build a summary from raw observations.
    pub fn from_values(values: Vec<i64>) -> Self {
        let mut summary = Self::default();
        for value in &values {
            summary.push(*value);
        }
        summary.finish(values);
        summary
    }
}

/// Nearest-rank percentile over a sorted, non-empty slice.
///
/// Nearest rank rather than interpolation: a percentile of a handful of
/// integer millisecond observations should be an observation somebody actually
/// recorded, not a fraction between two.
fn nearest_rank(sorted: &[i64], percentile: usize) -> i64 {
    let rank = (percentile * sorted.len()).div_ceil(100).max(1);
    sorted[rank.min(sorted.len()) - 1]
}
