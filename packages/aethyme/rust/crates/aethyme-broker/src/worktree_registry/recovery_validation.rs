//! Validating a recovery registry before it is trusted.

use super::*;

#[cfg(unix)]
pub(super) fn validate_recovery_registry_directory(
    path: &Path,
    metadata: &Metadata,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: geteuid has no pointer arguments or caller-side memory preconditions.
    let effective_uid = unsafe { libc::geteuid() };
    if metadata.file_type().is_symlink()
        || !metadata.is_dir()
        || metadata.uid() != effective_uid
        || metadata.mode() & 0o022 != 0
    {
        return Err(invalid(format!(
            "registry directory {} is not a private directory owned by the current user",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(not(unix))]
pub(super) fn validate_recovery_registry_directory(
    _path: &Path,
    metadata: &Metadata,
) -> io::Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid("registry directory is not a real directory"));
    }
    Ok(())
}

pub(super) fn validate_recovery_regular_file(
    path: &Path,
    metadata: &Metadata,
    lock: bool,
) -> io::Result<()> {
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(invalid(format!(
            "registry artifact {} is not a regular file",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no pointer arguments or caller-side memory preconditions.
        let effective_uid = unsafe { libc::geteuid() };
        if metadata.nlink() != 1 || metadata.uid() != effective_uid {
            return Err(invalid(format!(
                "registry artifact {} is not a single-link file owned by the current user",
                path.display()
            )));
        }
        if lock && metadata.mode() & 0o022 != 0 {
            return Err(invalid("registry lock is writable by group or other users"));
        }
    }
    Ok(())
}

pub(super) fn validate_recovery_registry_schema(connection: &Connection) -> io::Result<()> {
    let mut statement = connection
        .prepare("SELECT type,name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name")
        .map_err(invalid)?;
    let objects = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(invalid)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(invalid)?;
    let expected = vec![
        (
            "table".to_owned(),
            "registry_meta".to_owned(),
            Some("CREATE TABLE registry_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)".to_owned()),
        ),
        (
            "table".to_owned(),
            "roots".to_owned(),
            Some("CREATE TABLE roots (key TEXT PRIMARY KEY, payload TEXT NOT NULL CHECK(length(CAST(payload AS BLOB)) <= 8192))".to_owned()),
        ),
    ];
    if objects != expected {
        return Err(invalid(
            "worktree registry schema differs from the supported exact schema",
        ));
    }
    Ok(())
}
