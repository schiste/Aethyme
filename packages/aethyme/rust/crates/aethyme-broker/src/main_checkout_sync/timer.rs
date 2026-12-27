//! Claiming the timer slot and backing off.

use super::*;

/// Claim the timer slot for a launcher: true at most once per interval per
/// repository (compare-and-set on the due time), and only while the timer
/// is enabled. The claim leaves a durable request the worker lane serves.
pub(crate) fn claim_timer_slot(store: &crate::BrokerStore, main_root: &Path, now_ms: i64) -> bool {
    let current = match store.meta_get(DUE_META_KEY) {
        Ok(value) => value,
        Err(_) => return false,
    };
    if current
        .as_deref()
        .and_then(|value| value.parse::<i64>().ok())
        .is_some_and(|due| due > now_ms)
    {
        return false;
    }
    let (config, _) = load_config(main_root);
    let Some(interval) = config.interval_ms() else {
        return false;
    };
    let next = now_ms.saturating_add(interval).to_string();
    if !store
        .meta_compare_and_set(DUE_META_KEY, current.as_deref(), &next)
        .unwrap_or(false)
    {
        return false;
    }
    crate::warn_unrecorded(
        "request the main-checkout sync lane",
        store.meta_set(REQUEST_META_KEY, &now_ms.to_string()),
    );
    true
}

/// Take a pending timer request: true once per request.
pub(super) fn take_timer_request(store: &crate::BrokerStore) -> bool {
    let Ok(Some(current)) = store.meta_get(REQUEST_META_KEY) else {
        return false;
    };
    if current.is_empty() {
        return false;
    }
    store
        .meta_compare_and_set(REQUEST_META_KEY, Some(&current), "")
        .unwrap_or(false)
}

pub(super) fn fetch_backoff_ms(config: &SyncConfig, failures: u32) -> i64 {
    let base = config.interval_ms().unwrap_or(15 * 60_000).max(60_000);
    base.saturating_mul(1_i64 << failures.min(10))
        .min(FETCH_BACKOFF_MAX_MS)
}
