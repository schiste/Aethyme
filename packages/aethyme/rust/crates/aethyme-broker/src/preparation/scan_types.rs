//! Limits and results of a cache scan.

use super::*;

pub(super) const FULL_TIMEOUT_KEY: &str = "preparation.shared_cache_inventory_full_timeout";

pub(super) const SHARED_CACHE_RETRY_ELAPSED: Duration = Duration::from_secs(10);

/// One shorter retry after a full foreground timeout. Keep walking until
/// the retry deadline so a smaller or faster store can still be decided.
pub(super) fn retry_scan_limits(
    scan_key: &str,
    stamp: Option<&str>,
    now: i64,
    take_hint: impl FnOnce(&str) -> bool,
) -> SharedCacheScanLimits {
    let mut limits = SharedCacheScanLimits::default();
    if let Some(checked) = stamp.and_then(|value| value.parse::<i64>().ok())
        && budget_check_need(Some(checked), now) == Some(ExclusiveNeed::BudgetCheckDue)
        && take_hint(&format!("{scan_key}:{checked}"))
    {
        limits.max_elapsed = SHARED_CACHE_RETRY_ELAPSED;
    }
    limits
}

#[derive(Clone, Copy)]
pub(super) struct SharedCacheScanLimits {
    pub(super) max_entries: usize,
    pub(super) max_depth: usize,
    pub(super) max_elapsed: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SharedCacheInventoryLimit {
    Time,
    Entries,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SharedCacheInventory {
    Absent,
    Complete {
        bytes: u64,
    },
    BoundedIncomplete {
        observed_bytes_lower_bound: u64,
        limit: SharedCacheInventoryLimit,
    },
    /// The scan stopped early because the bytes seen passed the budget.
    OverBudget {
        observed_bytes_lower_bound: u64,
    },
}

impl Default for SharedCacheScanLimits {
    fn default() -> Self {
        Self {
            max_entries: SHARED_CACHE_SCAN_MAX_ENTRIES,
            max_depth: SHARED_CACHE_SCAN_MAX_DEPTH,
            max_elapsed: SHARED_CACHE_SCAN_MAX_ELAPSED,
        }
    }
}
