//! Ending an activity and restoring the one it replaced.

use super::*;

impl PreparationCacheOperation {
    /// Whether this record describes a holder of the cache, not a waiter.
    pub(crate) fn holds_cache(self) -> bool {
        !matches!(self, Self::WaitingForCache)
    }
}

impl ActivityGuard {
    /// Stop reporting and return one summary per operation, in order.
    pub(crate) fn finish(mut self) -> Vec<PreparationCacheOperationSummary> {
        self.restore()
    }

    pub(super) fn restore(&mut self) -> Vec<PreparationCacheOperationSummary> {
        if self.restored {
            return Vec::new();
        }
        self.restored = true;
        let previous = self.previous.take();
        let reporter = ACTIVE.with(|active| std::mem::replace(&mut *active.borrow_mut(), previous));
        let Some(mut reporter) = reporter else {
            return Vec::new();
        };
        reporter.close();
        if reporter.wrote_record
            && let Some(path) = reporter.path.as_deref()
        {
            crate::warn_unrecorded(
                "remove the preparation-cache activity record",
                std::fs::remove_file(path),
            );
        }
        if let Some(directory) = reporter.directory.as_deref() {
            sweep_stale(directory, SystemTime::now());
        }
        reporter.summaries
    }
}
