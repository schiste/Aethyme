//! Refusing work while a response is pending.

use super::*;

/// The central read/write gate. It consults both the external durable marker
/// and the database journal, so restoring a supported database snapshot cannot
/// silently reopen Local content while the host-side marker remains present.
pub fn ensure_available(store: &CollaborationStore) -> Result<(), SensitiveError> {
    if read_marker(store)?.is_some() {
        return Err(SensitiveError::Quarantined);
    }
    let active: bool = store.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM local_sensitive_incidents)",
        [],
        |row| row.get(0),
    )?;
    if active {
        return Err(SensitiveError::Quarantined);
    }
    Ok(())
}

pub(super) fn ensure_available_at(
    project_dir: &Path,
    project_key: &str,
) -> Result<(), SensitiveError> {
    if read_marker_at(project_dir, project_key)?.is_some() {
        return Err(SensitiveError::Quarantined);
    }
    let database = project_dir.join("state.db");
    let metadata = fs::symlink_metadata(&database)?;
    if !metadata.file_type().is_file() {
        return Err(SensitiveError::Invalid(
            "collaboration database is not a regular file".into(),
        ));
    }
    let connection = rusqlite::Connection::open_with_flags(
        &database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let active: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_sensitive_incidents)",
        [],
        |row| row.get(0),
    )?;
    if active {
        return Err(SensitiveError::Quarantined);
    }
    Ok(())
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub(super) fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 128 && !label.chars().any(char::is_control)
}
