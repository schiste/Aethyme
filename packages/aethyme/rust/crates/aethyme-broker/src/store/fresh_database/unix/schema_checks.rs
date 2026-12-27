//! Schema version and integrity checks.

use super::*;

pub(super) fn strict_schema_version(connection: &Connection) -> Result<i64, BrokerError> {
    let value: String = connection.query_row(
        "SELECT value FROM meta WHERE key = 'schema_version'",
        [],
        |row| row.get(0),
    )?;
    value
        .parse::<i64>()
        .map_err(|_| refusal("broker schema version is not an integer"))
}

pub(super) fn strict_compatibility_floor(connection: &Connection) -> Result<i64, BrokerError> {
    let value: String = connection.query_row(
        "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
        [],
        |row| row.get(0),
    )?;
    value
        .parse::<i64>()
        .map_err(|_| refusal("broker compatibility floor is not an integer"))
}

pub(super) fn read_compatibility_floor(
    connection: &Connection,
) -> Result<Option<i64>, BrokerError> {
    let value: Option<String> = connection
        .query_row(
            "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    value
        .map(|value| {
            value
                .parse::<i64>()
                .map_err(|_| refusal("broker compatibility floor is not an integer"))
        })
        .transpose()
}

pub(super) fn verify_integrity(connection: &Connection) -> Result<(), BrokerError> {
    // The 64 MiB page cap bounds the input. This build does not enable
    // rusqlite's progress-handler feature, so the scan has a practical
    // size bound but no hard execution deadline.
    let mut statement = connection.prepare("PRAGMA integrity_check")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut messages = Vec::new();
    for row in rows {
        if messages.len() >= FRESH_DATABASE_MAX_INTEGRITY_ROWS {
            return Err(refusal("SQLite integrity result exceeded its row bound"));
        }
        let message = row?;
        if message.len() > 4096 {
            return Err(refusal("SQLite integrity result exceeded its byte bound"));
        }
        messages.push(message);
    }
    if messages.len() != 1 || messages.first().map(String::as_str) != Some("ok") {
        return Err(refusal(
            "fresh database SQLite integrity check did not return exactly ok",
        ));
    }
    Ok(())
}
