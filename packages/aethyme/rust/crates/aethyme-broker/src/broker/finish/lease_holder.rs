//! What the holder of a lease is doing.

use super::*;

impl Broker {
    /// Status of the session holding a lease, for a refusal that can be acted on.
    pub(in super::super) fn lease_holder_status(&self, session_id: i64) -> Option<String> {
        self.store_ref()
            .session(session_id)
            .ok()
            .map(|session| session.status.as_str().to_string())
    }

    pub(in super::super) fn lease_holder_context(&self, session_id: i64) -> Option<String> {
        self.store_ref()
            .session(session_id)
            .ok()
            .and_then(|session| session.context_label())
    }
}
