//! Preflight of an existing store's versions.

use super::*;

/// Refuse unsupported managed schemas before applying this binary's table/index definitions.
/// The writable migration repeats this under its transaction to close the
/// race with another opener between preflight and acquiring the write lock.
pub(super) fn preflight_managed_storage_schema_through(
    conn: &Connection,
    max_supported_version: u32,
) -> Result<(), HostResourceError> {
    let version: Option<rusqlite::types::Value> = conn
        .query_row(
            "SELECT value FROM managed_storage_meta WHERE key='schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let version = match version {
        Some(rusqlite::types::Value::Integer(version)) => version,
        Some(_) => {
            return Err(HostResourceError::InvalidRequest(
                "managed storage schema version is not an integer".into(),
            ));
        }
        None => {
            return Err(HostResourceError::InvalidRequest(
                "managed storage schema version is missing".into(),
            ));
        }
    };
    if !(1..=i64::from(max_supported_version)).contains(&version) {
        return Err(HostResourceError::InvalidRequest(format!(
            "unsupported managed storage schema {version}"
        )));
    }
    Ok(())
}

pub(super) fn preflight_existing_store_versions(
    conn: &Connection,
) -> Result<(), HostResourceError> {
    preflight_existing_store_versions_through(conn, MANAGED_STORAGE_SCHEMA_VERSION)
}

pub(super) fn preflight_existing_store_versions_through(
    conn: &Connection,
    max_managed_schema_version: u32,
) -> Result<(), HostResourceError> {
    for (table, managed) in [("meta", false), ("managed_storage_meta", true)] {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )?;
        if exists {
            if managed {
                preflight_managed_storage_schema_through(conn, max_managed_schema_version)?;
            } else {
                validate_schema(conn)?;
            }
        }
    }
    Ok(())
}
