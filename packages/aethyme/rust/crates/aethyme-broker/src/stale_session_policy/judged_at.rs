//! When the abandonment lane last judged a session.

use super::*;

/// Record that the abandonment lane judged a session now.
pub(crate) fn record_abandonment_judged(store: &mut crate::BrokerStore, now_ms: i64) {
    update_without_waiting(store, LAST_JUDGED_META_KEY, |_| Some(now_ms.to_string()));
}

/// When the abandonment lane last judged a session, if ever recorded.
pub(crate) fn abandonment_last_judged_at(store: &crate::BrokerStore) -> Option<i64> {
    meta_ms(store, LAST_JUDGED_META_KEY)
}

pub(super) fn meta_ms(store: &crate::BrokerStore, key: &str) -> Option<i64> {
    store
        .meta_get(key)
        .ok()
        .flatten()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
}
