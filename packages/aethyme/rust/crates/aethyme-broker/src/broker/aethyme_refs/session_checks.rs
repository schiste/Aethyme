//! What a session record says about a ref's age.

use super::*;

impl<'a> Sessions<'a> {
    pub(super) fn new(broker: &'a crate::Broker) -> Self {
        Self {
            broker,
            cache: BTreeMap::new(),
        }
    }

    pub(super) fn get(&mut self, id: i64) -> Option<&crate::Session> {
        let broker = self.broker;
        self.cache
            .entry(id)
            .or_insert_with(|| broker.store_ref().session(id).ok())
            .as_ref()
    }
}

/// The time the session was cleaned, else closed.
pub(super) fn cleaned_or_closed_at(session: &crate::Session) -> Option<i64> {
    session.cleanup_completed_at.or(session.closed_at)
}

pub(super) fn expired(at: i64, now: i64) -> bool {
    now.saturating_sub(at) >= EXPIRY_MS
}
