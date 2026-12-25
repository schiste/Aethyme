//! Reading and bounding the parked records.

use super::*;

/// The parked record of `session_id`, read from `store` (a snapshot is
/// enough).
pub(crate) fn parked_checkout_in(
    store: &crate::BrokerStore,
    session_id: i64,
) -> Option<ParkedCheckout> {
    store
        .meta_get(CHECKOUT_PARKED_KEY)
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_str::<BTreeMap<i64, ParkedCheckout>>(&value).ok())
        .and_then(|mut parked| parked.remove(&session_id))
}

/// The sessions whose checkout is recorded as parked, read from `store`.
/// `None` when the record cannot be read or parsed: the caller then treats
/// no session as parked.
pub(crate) fn parked_session_ids_in(
    store: &crate::BrokerStore,
) -> Option<std::collections::BTreeSet<i64>> {
    let value = store.meta_get(CHECKOUT_PARKED_KEY).ok()?;
    let Some(value) = value else {
        return Some(std::collections::BTreeSet::new());
    };
    serde_json::from_str::<BTreeMap<i64, ParkedCheckout>>(&value)
        .ok()
        .map(|parked| parked.into_keys().collect())
}

/// Record `record` for `session_id` in `stored`, keeping at most `max`
/// records: the lowest-id clean record goes first, and a record of a park
/// that held unsaved work is never evicted. `false` (nothing inserted) when
/// the map is full of such records.
pub(super) fn insert_parked_bounded(
    stored: &mut BTreeMap<i64, ParkedCheckout>,
    session_id: i64,
    record: ParkedCheckout,
    max: usize,
) -> bool {
    if !stored.contains_key(&session_id) && stored.len() >= max {
        let Some(evict) = stored
            .iter()
            .find(|(_, parked)| parked.snapshot.is_none())
            .map(|(id, _)| *id)
        else {
            return false;
        };
        stored.remove(&evict);
    }
    stored.insert(session_id, record);
    true
}

impl Broker {
    /// The parked record of `session_id`, if its checkout is parked.
    pub(crate) fn parked_checkout(&self, session_id: i64) -> Option<ParkedCheckout> {
        parked_checkout_in(self.store_ref(), session_id)
    }
}
