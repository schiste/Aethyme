//! Empty records, ages and digest shape.

use super::*;

pub(super) fn empty_reconciliation() -> StorageReconciliation {
    StorageReconciliation {
        schema_version: STORAGE_RECONCILIATION_SCHEMA_VERSION,
        on_disk_count: 0,
        git_registered_count: 0,
        ledger_claimed_count: 0,
        retired_count: 0,
        entries: Vec::new(),
    }
}

pub(super) fn age_days(path: &Path, now: i64) -> Option<u32> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let timestamp = modified.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64;
    let days = now.saturating_sub(timestamp) / DAY_MS;
    Some(u32::try_from(days).unwrap_or(u32::MAX))
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub(super) fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
