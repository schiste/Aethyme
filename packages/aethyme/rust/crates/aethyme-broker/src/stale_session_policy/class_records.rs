//! Remembered classifications.

use super::*;

/// Every remembered classification by session id; unreadable state is empty.
pub(crate) fn read_class_records(store: &crate::BrokerStore) -> BTreeMap<i64, ClassRecord> {
    store
        .meta_get(CLASSES_META_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<BTreeMap<i64, ClassRecord>>(&raw).ok())
        .unwrap_or_default()
}

/// Remember `record` for `session_id` (best effort, never waiting on another
/// database writer), keeping the newest [`CLASSES_MAX`] sessions.
pub(crate) fn remember_class(store: &mut crate::BrokerStore, session_id: i64, record: ClassRecord) {
    update_without_waiting(store, CLASSES_META_KEY, |raw| {
        let mut records = raw
            .and_then(|raw| serde_json::from_str::<BTreeMap<i64, ClassRecord>>(raw).ok())
            .unwrap_or_default();
        if records.get(&session_id) == Some(&record) {
            return None;
        }
        records.insert(session_id, record);
        while records.len() > CLASSES_MAX {
            records.pop_first();
        }
        Some(serde_json::to_string(&records).unwrap_or_default())
    });
}
