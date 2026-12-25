//! Cutoffs and modification times.

use super::*;

pub fn days_ago(now_ms: u64, days: u64) -> u64 {
    now_ms.saturating_sub(days.saturating_mul(DAY_MS))
}

pub fn hours_ago(now_ms: u64, hours: u64) -> u64 {
    now_ms.saturating_sub(hours.saturating_mul(HOUR_MS))
}

pub(super) fn mtime_ms(metadata: &fs::Metadata) -> u64 {
    crate::storage_ledger::mtime_ms(metadata)
}
