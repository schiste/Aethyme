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
    let (_, minimum) = read_markers(conn)?;
    Ok(minimum.is_some_and(|minimum| supported >= minimum))
}

/// Read the version and compatibility floor from the same SQLite snapshot.
/// Only a missing row may be interpreted as a missing marker.
pub(super) fn read_markers(conn: &Connection) -> Result<(i64, Option<i64>), BrokerError> {
    let (version, minimum): (Option<String>, Option<String>) = conn.query_row(
        "SELECT (SELECT value FROM meta WHERE key='schema_version'),
                (SELECT value FROM meta WHERE key='min_compatible_schema')",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let parse = |name: &str, value: String, lower: i64| {
        value
            .parse::<i64>()
            .ok()
            .filter(|value| *value >= lower)
            .ok_or_else(|| BrokerError::InvalidSchemaMetadata(name.into()))
    };
    let found = version
        .map(|v| parse("schema_version", v, 0))
        .transpose()?
        .unwrap_or(0);
    let floor = minimum
        .map(|v| parse("min_compatible_schema", v, 1))
        .transpose()?;
    Ok((found, floor))
}

/// Revalidate an already-open controller before a checkout lifecycle mutation.
/// Read both markers in one SQLite statement, without repair or migration.
/// A compatible additive future schema remains usable; an unreadable marker
/// must never silently turn into permission to mutate a checkout.
pub(crate) fn require_live_schema_compatible(conn: &Connection) -> Result<(), BrokerError> {
    let (found, minimum) = read_markers(conn)?;
    let minimum = minimum
        .ok_or_else(|| BrokerError::InvalidSchemaMetadata("min_compatible_schema".into()))?;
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
