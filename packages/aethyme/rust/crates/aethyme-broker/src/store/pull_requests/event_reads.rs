//! Read events in order.

use super::*;

impl BrokerStore {
    /// Events with id > `after_id`, optionally filtered to kinds starting
    /// with `kind_prefix` (e.g. "merge." or the exact "lease.overlap"),
    /// oldest first, up to `limit`.
    pub fn events_after_filtered(
        &self,
        after_id: i64,
        limit: i64,
        kind_prefix: Option<&str>,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events WHERE id > ?1 AND (?3 IS NULL OR kind LIKE ?3 || '%')
             ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![after_id, limit, kind_prefix], |row| {
            Ok(Event {
                id: row.get(0)?,
                schema_version: row.get(1)?,
                ts: row.get(2)?,
                kind: row.get(3)?,
                session_id: row.get(4)?,
                payload_json: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Events owned by one session, in durable event-id order. This is a
    /// session filter, not a complete view of global or peer coordination.
    pub fn session_events_after_filtered(
        &self,
        session_id: i64,
        after_id: i64,
        limit: i64,
        kind_prefix: Option<&str>,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events WHERE session_id = ?1 AND id > ?2
               AND (?4 IS NULL OR kind LIKE ?4 || '%')
             ORDER BY id LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![session_id, after_id, limit, kind_prefix], |row| {
            Ok(Event {
                id: row.get(0)?,
                schema_version: row.get(1)?,
                ts: row.get(2)?,
                kind: row.get(3)?,
                session_id: row.get(4)?,
                payload_json: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Events with id > `after_id`, oldest first, up to `limit`. This is
    /// the tail/replay cursor API (`events --follow` polls it).
    pub fn events_after(&self, after_id: i64, limit: i64) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events WHERE id > ?1 ORDER BY id LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![after_id, limit], |row| {
            Ok(Event {
                id: row.get(0)?,
                schema_version: row.get(1)?,
                ts: row.get(2)?,
                kind: row.get(3)?,
                session_id: row.get(4)?,
                payload_json: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Events of one kind recorded at or after `since_ms`, newest first.
    /// Walks the `(kind, id)` index backwards, so it stays cheap on a large
    /// event table.
    pub(crate) fn recent_events_of_kind(
        &self,
        kind: &str,
        since_ms: i64,
        limit: i64,
    ) -> Result<Vec<Event>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events
             WHERE kind = ?1 AND ts >= ?2
             ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![kind, since_ms, limit], event_from_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
