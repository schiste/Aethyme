//! Recent events and latest session events.

use super::*;

impl BrokerStore {
    /// Most recent event rows for an offline report, newest first.
    pub(crate) fn recent_events(
        &self,
        limit: i64,
        session_id: Option<i64>,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events
             WHERE (?2 IS NULL OR session_id = ?2)
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit, session_id], event_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Most recent gate events for report provenance, including cache hits
    /// (which intentionally do not duplicate rows in `gate_results`).
    pub(crate) fn recent_gate_events(
        &self,
        limit: i64,
        session_id: Option<i64>,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events
             WHERE kind IN ('gate.pass', 'gate.fail', 'gate.cancelled', 'gate.error', 'gate.cached')
               AND (?2 IS NULL OR session_id = ?2)
             ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit, session_id], event_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Latest executed or cache-resolved gate activity for one session.
    pub fn latest_session_gate_event(&self, session_id: i64) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1
                   AND kind IN ('gate.pass', 'gate.fail', 'gate.cancelled', 'gate.error', 'gate.cached')
                 ORDER BY id DESC LIMIT 1",
                [session_id],
                |row| {
                    Ok(Event {
                        id: row.get(0)?,
                        schema_version: row.get(1)?,
                        ts: row.get(2)?,
                        kind: row.get(3)?,
                        session_id: row.get(4)?,
                        payload_json: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(BrokerError::from)
    }

    pub fn latest_session_graph_integrity_event(
        &self,
        session_id: i64,
    ) -> Result<Option<Event>, BrokerError> {
        self.conn
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::GRAPH_INTEGRITY_CHECKED],
                event_from_row,
            )
            .optional()
            .map_err(BrokerError::from)
    }
}
