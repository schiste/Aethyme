//! Read lease release events.

use super::*;

impl BrokerStore {
    /// Lease release request events, oldest first.
    ///
    /// This query is limited to the four event kinds interpreted by the
    /// release-request consumer. Keep `events_after_filtered` for callers that
    /// need arbitrary event-kind prefixes.
    pub(crate) fn lease_release_events(&self) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events
             WHERE kind IN (?1, ?2, ?3, ?4)
             ORDER BY id",
        )?;
        let rows = stmt.query_map(
            params![
                crate::events::LEASE_RELEASE_REQUESTED,
                crate::events::LEASE_RELEASE_ACKED,
                crate::events::LEASE_RELEASE_DECLINED,
                crate::events::LEASE_RELEASE_GRANTED,
            ],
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
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Release requests involving one session and their explicit outcomes.
    /// Invalid payloads are ignored, as in the full-history consumer.
    pub(crate) fn session_lease_release_events(
        &self,
        session_id: i64,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "WITH requests AS MATERIALIZED (
                SELECT id FROM events WHERE kind = ?1 AND CASE WHEN json_valid(payload_json)
                    THEN json_extract(payload_json, '$.requester_session_id') = ?2
                      OR json_extract(payload_json, '$.holder_session_id') = ?2
                    ELSE 0 END
             )
             SELECT id, schema_version, ts, kind, session_id, payload_json FROM events
             WHERE id IN (SELECT id FROM requests)
                OR (kind IN (?3, ?4, ?5) AND CASE WHEN json_valid(payload_json)
                    THEN json_extract(payload_json, '$.request_id') IN (SELECT id FROM requests)
                    ELSE 0 END)
             ORDER BY id",
        )?;
        let rows = stmt.query_map(
            params![
                crate::events::LEASE_RELEASE_REQUESTED,
                session_id,
                crate::events::LEASE_RELEASE_ACKED,
                crate::events::LEASE_RELEASE_DECLINED,
                crate::events::LEASE_RELEASE_GRANTED
            ],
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
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Find holders using the time index, then read their history by
    /// (session_id, kind, id). The unary plus signs exclude SQLite plans
    /// that walk the complete kind or session index to form the union.
    pub(crate) fn status_lease_release_events(
        &self,
        after: i64,
        since: i64,
        recent_resolutions: &std::collections::HashSet<i64>,
        unheld: &std::collections::HashSet<i64>,
    ) -> Result<Vec<Event>, BrokerError> {
        if unheld.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events WHERE kind = ?1 AND id > ?2 AND session_id IN (
                 SELECT +session_id FROM events WHERE ts >= ?3 AND +kind = ?1
                 UNION SELECT value FROM json_each(?4)
                 INTERSECT SELECT value FROM json_each(?5)
             )",
        )?;
        let rows = stmt.query_map(
            params![
                crate::events::LEASE_RELEASED,
                after,
                since,
                serde_json::json!(recent_resolutions).to_string(),
                serde_json::json!(unheld).to_string()
            ],
            event_from_row,
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Lease releases after a request event, for every holder in one read.
    /// `lease_requests` applies each holder's own window.
    pub(crate) fn lease_release_events_since(
        &self,
        after_event_id: i64,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events
             WHERE kind = ?1 AND id > ?2
             ORDER BY id",
        )?;
        let rows = stmt.query_map(
            params![crate::events::LEASE_RELEASED, after_event_id],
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
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
