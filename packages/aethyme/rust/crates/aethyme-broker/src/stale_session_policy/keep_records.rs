//! Why the abandonment lane last kept a session.

use super::*;

/// Every remembered keep by session id; unreadable state is empty.
pub(crate) fn read_keep_records(store: &crate::BrokerStore) -> BTreeMap<i64, KeepRecord> {
    store
        .meta_get(LAST_KEEP_META_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<BTreeMap<i64, KeepRecord>>(&raw).ok())
        .unwrap_or_default()
}

/// Remember why the abandonment lane kept `session_id` (best effort, never
/// waiting on another writer), or forget it with `None` once it closed.
pub(crate) fn remember_keep(
    store: &mut crate::BrokerStore,
    session_id: i64,
    keep: Option<KeepRecord>,
) {
    update_without_waiting(store, LAST_KEEP_META_KEY, |raw| {
        let mut records = raw
            .and_then(|raw| serde_json::from_str::<BTreeMap<i64, KeepRecord>>(raw).ok())
            .unwrap_or_default();
        match &keep {
            Some(keep) => {
                if records.get(&session_id) == Some(keep) {
                    return None;
                }
                records.insert(session_id, keep.clone());
            }
            None => {
                records.remove(&session_id)?;
            }
        }
        while records.len() > CLASSES_MAX {
            records.pop_first();
        }
        Some(serde_json::to_string(&records).unwrap_or_default())
    });
}
