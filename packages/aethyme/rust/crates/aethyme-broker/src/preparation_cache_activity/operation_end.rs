//! Leaving an operation and summarizing it.

use super::*;

/// Close the open operation.
pub(crate) fn leave() {
    with_reporter(Reporter::close);
}

impl Open {
    pub(super) fn summary(&self) -> PreparationCacheOperationSummary {
        PreparationCacheOperationSummary {
            operation: self.record.operation,
            detail: self.record.detail.clone(),
            elapsed_ms: self.started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            items_done: self.record.items_done,
            bytes_observed: self.record.bytes_observed,
            outcome: self.outcome,
        }
    }
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.as_millis().min(i64::MAX as u128) as i64
        })
}
