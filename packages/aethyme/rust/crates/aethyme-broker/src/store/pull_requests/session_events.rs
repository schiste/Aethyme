//! Latest holder, install and finish events.

use super::*;

impl BrokerStore {
    /// Latest `session.holder_gone` event for one session.
    pub fn latest_session_holder_gone_event(
        &self,
        session_id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_HOLDER_GONE],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// Latest `session.install_recorded` event for one session: the build
    /// that was installed when the session started or was adopted.
    pub fn latest_session_install_event(
        &self,
        session_id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_INSTALL_RECORDED],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// Latest durable finish handoff for one session.
    pub fn latest_session_finished_event(
        &self,
        session_id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_FINISHED],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }

    /// Latest durable finish handoff across all sessions registered for
    /// exactly one worktree path, including cleaned sessions.
    pub fn latest_worktree_finished_event(
        &self,
        worktree_path: &str,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT events.id, events.schema_version, events.ts, events.kind,
                        events.session_id, events.payload_json
                 FROM events
                 JOIN sessions ON sessions.id = events.session_id
                 WHERE sessions.worktree_path = ?1 AND events.kind = ?2
                 ORDER BY events.id DESC LIMIT 1",
                params![worktree_path, crate::events::SESSION_FINISHED],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }
}
