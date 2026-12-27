//! The stored churn counts.

use super::*;

pub(super) fn read(store: &BrokerStore) -> BTreeMap<i64, ChurnDay> {
    store
        .meta_get(SESSION_CHURN_KEY)
        .ok()
        .flatten()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub(super) fn update(store: &BrokerStore, change: impl Fn(&mut ChurnDay)) {
    let day = crate::clock::epoch_ms() / DAY_MS;
    for _ in 0..4 {
        let before = store.meta_get(SESSION_CHURN_KEY).ok().flatten();
        let mut days: BTreeMap<i64, ChurnDay> = before
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        days.retain(|kept, _| *kept > day - DAYS_KEPT);
        change(days.entry(day).or_default());
        let Ok(text) = serde_json::to_string(&days) else {
            return;
        };
        match store.meta_compare_and_set(SESSION_CHURN_KEY, before.as_deref(), &text) {
            Ok(true) | Err(_) => return,
            Ok(false) => {}
        }
    }
}
