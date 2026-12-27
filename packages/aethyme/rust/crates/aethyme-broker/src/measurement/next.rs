//! What to measure next, and the budget verdict.

use super::*;

impl SizeRecords {
    /// The one path a routine pass should spend its measurement budget on.
    ///
    /// Paths missing either measurement come first, because a missing
    /// observation is what makes a total a floor and closing that gap is worth
    /// more than refreshing a figure that is merely old. After those, the
    /// oldest complete record past `ttl_ms`.
    /// `None` when every path carries a record younger than the TTL, which is
    /// the steady state: warming stops on its own once it is done.
    ///
    /// Ties resolve to the earlier entry in `paths`, so a caller passing them
    /// in a stable order gets a stable rotation rather than measuring the same
    /// directory forever.
    pub fn next_to_measure(&self, paths: &[String], now_ms: i64, ttl_ms: i64) -> Option<String> {
        let mut due: Option<(i64, &String)> = None;
        for path in paths {
            let measured_at = match self.records.get(path) {
                // Missing bytes or inodes. Ranked ahead of every real timestamp.
                None => i64::MIN,
                Some(record) if record.inodes.is_none() => i64::MIN,
                Some(record) if now_ms.saturating_sub(record.measured_at_ms) >= ttl_ms => {
                    record.measured_at_ms
                }
                Some(_) => continue,
            };
            if due.is_none_or(|(best, _)| measured_at < best) {
                due = Some((measured_at, path));
            }
        }
        due.map(|(_, path)| path.clone())
    }
}

/// Judge a total against the budget, refusing to answer when it cannot.
///
/// The asymmetry is the point. Over-budget survives an incomplete total
/// because unmeasured bytes are still bytes; under-budget does not, because
/// the one thing that could overturn it is the thing that was skipped.
pub fn budget_verdict(total: &MeasuredTotal, budget: u64) -> BudgetVerdict {
    if budget == 0 {
        return BudgetVerdict::Unset;
    }
    // One definition of the boundary, shared with the ordering rule.
    if crate::reclaim_order::over_budget(total.bytes, budget) {
        return BudgetVerdict::Over;
    }
    if total.complete() {
        BudgetVerdict::Within
    } else {
        BudgetVerdict::Unknown
    }
}
