//! Record the oldest binary that may still open the database.

use super::*;

/// Record [`MIN_COMPATIBLE_SCHEMA`], never lowering a value a newer binary
/// already wrote: that binary knows about migrations this one does not.
pub(super) fn record_min_compatible_schema(conn: &Connection) -> Result<(), BrokerError> {
    record_min_compatible_schema_floor(conn, MIN_COMPATIBLE_SCHEMA)
}

pub(super) fn compatibility_floor_for_migration(version: i64) -> Option<i64> {
    if version >= TASK_LEASE_PROTOCOL_SCHEMA {
        Some(TASK_LEASE_PROTOCOL_SCHEMA)
    } else if version >= ARTIFACT_USE_PROTOCOL_SCHEMA {
        Some(ARTIFACT_USE_PROTOCOL_SCHEMA)
    } else if version >= EXECUTION_PROFILE_CACHE_SCHEMA {
        Some(EXECUTION_PROFILE_CACHE_SCHEMA)
    } else if version >= CLEARED_GATE_HISTORY_SCHEMA {
        Some(CLEARED_GATE_HISTORY_SCHEMA)
    } else {
        None
    }
}

pub(crate) fn record_min_compatible_schema_floor(
    conn: &Connection,
    minimum: i64,
) -> Result<(), BrokerError> {
    // Read first. The upsert takes the database write lock even when its
    // `WHERE` makes it a no-op, and every open runs this -- including each
    // running coordinated operation's 10-second heartbeat -- so on a busy
    // repository an already-recorded floor cost a write-lock round trip per
    // open and queued behind every other writer.
    let recorded: Option<i64> = rusqlite::OptionalExtension::optional(conn.query_row(
        "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'min_compatible_schema'",
        [],
        |row| row.get(0),
    ))?;
    if recorded.is_some_and(|recorded| recorded >= minimum) {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('min_compatible_schema', ?1)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value
         WHERE CAST(meta.value AS INTEGER) < CAST(excluded.value AS INTEGER)",
        [minimum.to_string()],
    )?;
    Ok(())
}
