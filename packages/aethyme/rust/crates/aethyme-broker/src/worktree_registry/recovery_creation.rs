//! Creating the fresh recovery registry.

use super::*;

#[cfg(unix)]
pub(super) fn create_recovery_registry_directory(host_operation_database: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    let directory = registry_directory(host_operation_database)?;
    let parent = directory
        .parent()
        .ok_or_else(|| invalid("worktree registry has no parent directory"))?;
    real_directory(parent)?;
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(&directory)?;
    let metadata = fs::symlink_metadata(&directory)?;
    validate_recovery_registry_directory(&directory, &metadata)?;
    sync_registry_namespace(host_operation_database)
}

#[cfg(not(unix))]
pub(super) fn create_recovery_registry_directory(
    _host_operation_database: &Path,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "fresh-root recovery requires Unix directory durability",
    ))
}

#[cfg(unix)]
pub(super) fn initialize_fresh_recovery_registry(host_operation_database: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    let database_path = registry_path(host_operation_database)?;
    let directory = database_path
        .parent()
        .ok_or_else(|| invalid("worktree registry has no directory"))?;
    let directory_metadata = fs::symlink_metadata(directory)?;
    validate_recovery_registry_directory(directory, &directory_metadata)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let file = match options.open(&database_path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error),
    };
    file.sync_all()?;
    let created_identity = recovery_artifact_identity(&file.metadata()?);
    drop(file);
    let open_path = fs::canonicalize(directory)?.join("registry.sqlite3");
    let connection = Connection::open_with_flags(
        &open_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(invalid)?;
    let named_before = fs::symlink_metadata(&database_path)?;
    if recovery_artifact_identity(&named_before) != created_identity {
        return Err(invalid(
            "new recovery registry database changed before initialization",
        ));
    }
    connection
        .busy_timeout(Duration::from_millis(25))
        .map_err(invalid)?;
    connection
        .execute_batch(
            "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA max_page_count=8192;",
        )
        .map_err(invalid)?;
    let version: u32 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(invalid)?;
    let object_count: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
            [],
            |row| row.get(0),
        )
        .map_err(invalid)?;
    if version != 0 || object_count != 0 {
        return Err(invalid("new recovery registry database is not empty"));
    }
    connection
        .execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE roots (key TEXT PRIMARY KEY, payload TEXT NOT NULL CHECK(length(CAST(payload AS BLOB)) <= 8192));
             CREATE TABLE registry_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             PRAGMA user_version=1;
             COMMIT;",
        )
        .map_err(invalid)?;
    let named_after = fs::symlink_metadata(&database_path)?;
    if !same_recovery_artifact_object(&recovery_artifact_identity(&named_after), &created_identity)
    {
        return Err(invalid(
            "recovery registry database changed during initialization",
        ));
    }
    drop(connection);
    sync_registry_database(host_operation_database)
}

#[cfg(not(unix))]
pub(super) fn initialize_fresh_recovery_registry(
    _host_operation_database: &Path,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "fresh-root recovery requires Unix no-follow database creation",
    ))
}
