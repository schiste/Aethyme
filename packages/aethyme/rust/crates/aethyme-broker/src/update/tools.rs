//! Unpacking with tar and inspecting the broker schema.

use super::*;

pub(super) fn run_tar(
    args: &[&str],
    archive: &Path,
    destination: Option<&Path>,
) -> Result<String, String> {
    let mut command = Command::new("tar");
    command.args(args).arg(archive);
    if let Some(destination) = destination {
        command.arg("-C").arg(destination);
    }
    let output = command
        .output()
        .map_err(|error| format!("run tar: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "tar failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn inspect_current_broker_schema(
    compatibility: &ReleaseCompatibility,
) -> Result<(), String> {
    let cwd =
        std::env::current_dir().map_err(|error| format!("resolve current directory: {error}"))?;
    let database = cwd.join(".aethyme/broker.db");
    if !database.is_file() {
        return Ok(());
    }
    inspect_broker_schema_at(&database, compatibility)
}

pub(super) fn inspect_broker_schema_at(
    database: &Path,
    compatibility: &ReleaseCompatibility,
) -> Result<(), String> {
    let connection = rusqlite::Connection::open_with_flags(
        database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("inspect broker schema {}: {error}", database.display()))?;
    let schema: i64 = connection
        .query_row(
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("read broker schema {}: {error}", database.display()))?;
    let supported = &compatibility.broker_storage;
    if schema < supported.minimum_readable_schema {
        return Err(format!(
            "broker schema {schema} is older than the oldest schema {} the target release reads; run the update outside this repository or choose a compatible release",
            supported.minimum_readable_schema
        ));
    }
    if schema > supported.current_schema {
        // The store's own rule: a newer database opens when its recorded
        // `min_compatible_schema` is within reach of the binary's schema.
        let compatible =
            crate::schema::schema_is_compatible_with(&connection, schema, supported.current_schema)
                .map_err(|error| format!("read broker schema {}: {error}", database.display()))?;
        if !compatible {
            return Err(format!(
                "broker schema {schema} is incompatible with target range {}..={}: its min_compatible_schema is missing or above the target's schema; run the update outside this repository or choose a newer release",
                supported.minimum_readable_schema, supported.current_schema
            ));
        }
    }
    Ok(())
}
