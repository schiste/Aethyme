//! Cache modes and why a cache is checked.

use super::*;

/// How a preparation holds the repository's shared cache.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharedCacheMode {
    /// Alone: no other preparation, sweep or rotation runs meanwhile.
    Exclusive,
    /// Alongside other preparations, per `[shared_cache] max_concurrent`.
    Shared,
}

impl SharedCacheMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exclusive => "exclusive",
            Self::Shared => "shared",
        }
    }
}

/// Why a preparation that could share the cache holds it alone instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExclusiveNeed {
    /// A rotation is unfinished or its state is unknown: nothing may run
    /// against the store until it is recovered.
    Recovery,
    /// The budget check is due and the cache was free.
    BudgetCheckDue,
    /// The budget check is a day late; this preparation waited for it.
    BudgetCheckOverdue,
}

impl ExclusiveNeed {
    pub(super) fn phase(self) -> &'static str {
        match self {
            Self::Recovery => "shared_cache_exclusive_for_recovery",
            Self::BudgetCheckDue => "shared_cache_exclusive_for_budget_check",
            Self::BudgetCheckOverdue => "shared_cache_exclusive_for_overdue_budget_check",
        }
    }
}

pub(super) fn budget_check_need(
    last_checked_ms: Option<i64>,
    now_ms: i64,
) -> Option<ExclusiveNeed> {
    let age = match last_checked_ms {
        Some(checked) => now_ms.saturating_sub(checked),
        // Never checked by a sharing-aware broker: measure at the first
        // free moment rather than making this preparation wait.
        None => SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS,
    };
    if age >= SHARED_CACHE_BUDGET_CHECK_OVERDUE_MS {
        Some(ExclusiveNeed::BudgetCheckOverdue)
    } else if age >= SHARED_CACHE_BUDGET_CHECK_INTERVAL_MS {
        Some(ExclusiveNeed::BudgetCheckDue)
    } else {
        None
    }
}

pub(super) fn shared_cache_budget_checked_key(cache_root: &Path) -> String {
    let digest = hash_text(&cache_root.to_string_lossy());
    format!("{SHARED_CACHE_BUDGET_CHECKED_KEY_PREFIX}{}", &digest[..12])
}
