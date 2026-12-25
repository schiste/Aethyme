//! Forgetting and persisting the not-due memo.

use super::*;

impl NotDueMemo {
    pub(super) fn forget(&mut self, broker: &Broker, session_id: i64) {
        if self.sessions.remove(&session_id).is_some() {
            self.persist(broker);
        }
    }

    pub(super) fn persist(&self, broker: &Broker) {
        let value = serde_json::to_string(self).unwrap_or_default();
        crate::warn_unrecorded(
            "remember when retirement candidates are due",
            broker
                .store_ref()
                .meta_set(SESSION_RETIREMENT_NOT_DUE_KEY, &value),
        );
    }
}
