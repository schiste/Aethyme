//! Append one event.

use super::*;

pub(crate) fn insert_event(
    conn: &Connection,
    ts: i64,
    kind: &str,
    session_id: Option<i64>,
    payload_json: Option<&str>,
) -> Result<i64, BrokerError> {
    conn.execute(
        "INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![EVENTS_SCHEMA_VERSION, ts, kind, session_id, payload_json],
    )?;
    Ok(conn.last_insert_rowid())
}
