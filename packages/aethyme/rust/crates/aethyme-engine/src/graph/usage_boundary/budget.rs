//! Compacting and comparing text.

use super::*;

impl ScanBudget {
    pub(super) fn new(budget_ms: Option<u64>) -> Self {
        Self {
            started_at: Instant::now(),
            max_duration: budget_ms.map(Duration::from_millis),
        }
    }

    pub(super) fn expired(&self) -> bool {
        self.max_duration
            .is_some_and(|max_duration| self.started_at.elapsed() >= max_duration)
    }
}
