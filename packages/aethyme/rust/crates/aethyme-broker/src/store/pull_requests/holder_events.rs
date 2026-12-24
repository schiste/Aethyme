//! Holder binding and abandonment events.

use super::*;

impl BrokerStore {
    /// Latest `session.holder_bound` event for one session: who holds it now.
    pub fn latest_session_holder_event(
        &self,
        session_id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_HOLDER_BOUND],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// Latest `session.abandoned` event for one session: the record an
    /// automatic close writes, with the evidence it closed on.
    pub fn latest_session_abandoned_event(
        &self,
        session_id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = 'session.abandoned'
                 ORDER BY id DESC LIMIT 1",
                [session_id],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// A different session the same holder process (`pid` and recorded start
    /// time) was bound to after `after_event_id` and after `after_ts`: the
    /// newest such session, or `None`. Reads only the event log.
    pub(crate) fn newer_holder_binding_elsewhere(
        &self,
        session_id: i64,
        after_event_id: i64,
        after_ts: i64,
        pid: i64,
        started: &str,
    ) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT session_id FROM events
                 WHERE kind = ?1 AND id > ?2 AND ts > ?3
                   AND session_id IS NOT NULL AND session_id <> ?4
                   AND json_extract(payload_json, '$.pid') = ?5
                   AND json_extract(payload_json, '$.started') = ?6
                 ORDER BY id DESC LIMIT 1",
                params![
                    crate::events::SESSION_HOLDER_BOUND,
                    after_event_id,
                    after_ts,
                    session_id,
                    pid,
                    started
                ],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// When the same holder process (`pid` and recorded start time) was first
    /// bound to a different session after `after_event_id` and `after_ts`:
    /// the moment it moved on from `session_id`. `None` when it has not.
    /// Same filter as [`Self::newer_holder_binding_elsewhere`]. Event log only.
    pub(crate) fn first_holder_binding_elsewhere_ts(
        &self,
        session_id: i64,
        after_event_id: i64,
        after_ts: i64,
        pid: i64,
        started: &str,
    ) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT ts FROM events
                 WHERE kind = ?1 AND id > ?2 AND ts > ?3
                   AND session_id IS NOT NULL AND session_id <> ?4
                   AND json_extract(payload_json, '$.pid') = ?5
                   AND json_extract(payload_json, '$.started') = ?6
                 ORDER BY id ASC LIMIT 1",
                params![
                    crate::events::SESSION_HOLDER_BOUND,
                    after_event_id,
                    after_ts,
                    session_id,
                    pid,
                    started
                ],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(BrokerError::from)
    }
}
