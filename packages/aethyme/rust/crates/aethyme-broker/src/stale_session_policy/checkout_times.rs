//! Early closes and resumes by checkout.

use super::*;

/// Every remembered `{checkout path: at_ms}` under `key`; unreadable is
/// empty.
pub(crate) fn read_checkout_times(store: &crate::BrokerStore, key: &str) -> BTreeMap<String, i64> {
    store
        .meta_get(key)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<BTreeMap<String, i64>>(&raw).ok())
        .unwrap_or_default()
}

fn remember_checkout_time(store: &mut crate::BrokerStore, key: &str, checkout: &str, at_ms: i64) {
    update_without_waiting(store, key, |raw| {
        let mut times = raw
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, i64>>(raw).ok())
            .unwrap_or_default();
        times.retain(|_, at| at_ms.saturating_sub(*at) < 7 * 24 * HOUR_MS);
        times.insert(checkout.to_string(), at_ms);
        while times.len() > CLASSES_MAX {
            times.pop_first();
        }
        Some(serde_json::to_string(&times).unwrap_or_default())
    });
}

/// Record an early close of the session at `checkout` (best effort).
pub(crate) fn record_early_close(store: &mut crate::BrokerStore, checkout: &str, at_ms: i64) {
    remember_checkout_time(store, EARLY_CLOSED_META_KEY, checkout, at_ms);
}

/// Record a reuse of `checkout` when its session was closed early within
/// [`EARLY_RESUME_WINDOW_MS`], counting
/// `session_abandonment_safe_closed_then_resumed`; true when it was.
pub(crate) fn record_resume_after_early_close(
    store: &mut crate::BrokerStore,
    checkout: &str,
    at_ms: i64,
) -> bool {
    let closed_at = read_checkout_times(store, EARLY_CLOSED_META_KEY)
        .get(checkout)
        .copied();
    let soon =
        closed_at.is_some_and(|closed| at_ms.saturating_sub(closed) < EARLY_RESUME_WINDOW_MS);
    if soon {
        crate::phase_telemetry::add(
            "session_abandonment_safe_closed_then_resumed",
            Duration::ZERO,
        );
        remember_checkout_time(store, EARLY_RESUMED_META_KEY, checkout, at_ms);
    }
    soon
}
