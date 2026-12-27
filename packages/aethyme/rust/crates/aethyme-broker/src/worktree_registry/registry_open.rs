//! Opening the registry database.

use super::*;

pub(super) fn open_registry(host_database: &Path, create: bool) -> io::Result<Connection> {
    open_registry_with_mode(host_database, create, create, REGISTRY_BUSY_TIMEOUT)
}

pub(super) fn open_existing_registry_for_write(host_database: &Path) -> io::Result<Connection> {
    open_registry_with_mode(host_database, false, true, REGISTRY_BUSY_TIMEOUT)
}

pub(super) fn open_registry_with_mode(
    host_database: &Path,
    create: bool,
    writable: bool,
    busy_timeout: Duration,
) -> io::Result<Connection> {
    let path = registry_path(host_database)?;
    if create {
        let parent = path
            .parent()
            .ok_or_else(|| invalid("registry has no parent"))?;
        fs::create_dir_all(parent)?;
        real_directory(parent)?;
        crate::host_state::protect_host_state_path(parent, true)?;
    }
    match regular_file(&path) {
        Ok(()) => {}
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
            }
            match options.open(&path) {
                Ok(file) => file.sync_all()?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => regular_file(&path)?,
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    }
    // SQLite NOFOLLOW rejects symlinks in parent components too (notably
    // macOS /var -> /private/var). Resolve only the verified private parent;
    // never canonicalize the database leaf and thereby accept a symlink.
    let path = fs::canonicalize(
        path.parent()
            .ok_or_else(|| invalid("registry has no parent"))?,
    )?
    .join("registry.sqlite3");
    let flags = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let connection = Connection::open_with_flags(&path, flags).map_err(invalid)?;
    connection.busy_timeout(busy_timeout).map_err(invalid)?;
    if create {
        // The registry itself must not become another unbounded artifact.
        // DELETE journaling avoids WAL growth pinned by a slow inventory reader.
        connection
            .execute_batch(
                "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA max_page_count=8192;",
            )
            .map_err(invalid)?;
        let version: u32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(invalid)?;
        match version {
            0 => connection.execute_batch("BEGIN IMMEDIATE;
                CREATE TABLE IF NOT EXISTS roots (key TEXT PRIMARY KEY, payload TEXT NOT NULL CHECK(length(CAST(payload AS BLOB)) <= 8192));
                CREATE TABLE IF NOT EXISTS registry_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                PRAGMA user_version=1; COMMIT;").map_err(invalid)?,
            1 => {},
            _ => return Err(invalid("unsupported worktree registry schema")),
        }
    }
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(invalid)?;
    if version != 1 {
        return Err(invalid("unsupported worktree registry schema"));
    }
    regular_file(&path)?;
    Ok(connection)
}
