//! Whether this binary may open a database of another schema version.

use super::*;

/// Whether this binary may use a database at `found`, a version newer than
/// its own, because every migration past [`SCHEMA_VERSION`] was declared
/// compatible. A database without the marker predates it and is refused.
pub fn newer_schema_is_compatible(conn: &Connection, found: i64) -> Result<bool, BrokerError> {
    schema_is_compatible_with(conn, found, SCHEMA_VERSION)
}

/// [`newer_schema_is_compatible`] for a binary whose own schema version is
/// `supported`, so the decision an older binary makes can be tested here.
pub(crate) fn schema_is_compatible_with(
    conn: &Connection,
    found: i64,
    supported: i64,
) -> Result<bool, BrokerError> {
    if found <= supported {
        return Ok(true);
    }
    let minimum: Option<i64> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'min_compatible_schema'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|value| value.parse().ok());
    Ok(minimum.is_some_and(|minimum| supported >= minimum))
}

/// Revalidate an already-open controller before a checkout lifecycle mutation.
/// Read both markers in one SQLite statement, without repair or migration.
/// A compatible additive future schema remains usable; an unreadable marker
/// must never silently turn into permission to mutate a checkout.
pub(crate) fn require_live_schema_compatible(conn: &Connection) -> Result<(), BrokerError> {
    let (version, minimum): (Option<String>, Option<String>) = conn.query_row(
        "SELECT (SELECT value FROM meta WHERE key='schema_version'),
                (SELECT value FROM meta WHERE key='min_compatible_schema')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let parse = |name: &str, value: Option<String>| -> Result<i64, BrokerError> {
        value
            .and_then(|value| value.parse::<i64>().ok())
            .filter(|value| *value > 0)
            .ok_or_else(|| BrokerError::InvalidSchemaMetadata(name.into()))
    };
    let found = parse("schema_version", version)?;
    let minimum = parse("min_compatible_schema", minimum)?;
    if minimum > SCHEMA_VERSION {
        return Err(BrokerError::SchemaTooNew {
            found: found.max(minimum),
            supported: SCHEMA_VERSION,
        });
    }
    if minimum > found || found < SCHEMA_VERSION {
        return Err(BrokerError::InvalidSchemaMetadata(
            "lifecycle controller observed a rewound or inconsistent schema".into(),
        ));
    }
    Ok(())
}
