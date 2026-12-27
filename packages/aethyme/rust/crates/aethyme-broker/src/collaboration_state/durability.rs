//! Database settings and the durability they give.

use super::*;

pub(super) fn configure(
    connection: &Connection,
    directory: &Path,
) -> rusqlite::Result<DurabilityProfile> {
    connection.busy_timeout(std::time::Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "wal")?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "fullfsync", true)?;
    connection.pragma_update(None, "checkpoint_fullfsync", true)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    let journal_mode: String =
        connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    let synchronous: i64 = connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    let full_fsync: bool = connection.pragma_query_value(None, "fullfsync", |row| row.get(0))?;
    Ok(assess(directory, journal_mode, synchronous, full_fsync))
}

/// The durability profile of a database in `directory` with these settings.
pub(super) fn assess(
    directory: &Path,
    journal_mode: String,
    synchronous: i64,
    full_fsync: bool,
) -> DurabilityProfile {
    let (filesystem, local) = filesystem_of(directory);
    let mut limitations = Vec::new();
    if !local {
        limitations.push(format!(
            "{filesystem} is not a local filesystem, so flush and lock semantics are not known"
        ));
    } else if !SUPPORTED_FILESYSTEMS.contains(&filesystem.as_str()) {
        limitations.push(format!(
            "{filesystem} is not a supported filesystem ({})",
            SUPPORTED_FILESYSTEMS.join(", ")
        ));
    }
    if !journal_mode.eq_ignore_ascii_case("wal") {
        limitations.push(format!("journal mode is {journal_mode}, not wal"));
    }
    if synchronous != 2 {
        limitations.push(format!("synchronous is {synchronous}, not FULL (2)"));
    }
    if cfg!(target_os = "macos") && !full_fsync {
        limitations
            .push("fullfsync is off, so commits are not flushed past the drive cache".into());
    }
    DurabilityProfile {
        filesystem,
        local,
        journal_mode,
        synchronous,
        full_fsync,
        supported: limitations.is_empty(),
        limitation: (!limitations.is_empty()).then(|| limitations.join("; ")),
    }
}
