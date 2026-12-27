//! Opening the journal for writing and reading.

use super::*;

pub(super) fn open_writer(path: &Path) -> io::Result<Connection> {
    validate_parent(path)?;
    validate_existing_file(path)?;
    validate_sqlite_sidecars(path, true)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let connection = Connection::open_with_flags(path, flags).map_err(sqlite_error)?;
    connection
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(sqlite_error)?;

    // Refuse unknown schemas before chmod, page-limit changes, or journal-mode
    // conversion. SQLite may first perform its own bounded rollback recovery.
    validate_schema_before_writer(&connection)?;
    let journal_mode: String = connection
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .map_err(sqlite_error)?;
    if !journal_mode.eq_ignore_ascii_case("delete") {
        return Err(invalid_data("rotation journal is not in DELETE mode"));
    }

    tighten_database_permissions(path)?;
    connection
        .pragma_update(None, "page_size", 4096_i64)
        .map_err(sqlite_error)?;
    let page_size: i64 = connection
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .map_err(sqlite_error)?;
    if page_size != 4096 {
        return Err(invalid_data("rotation journal page size is not bounded"));
    }
    connection
        .pragma_update(None, "journal_mode", "DELETE")
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "trusted_schema", "OFF")
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "journal_size_limit", 0_i64)
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "max_page_count", MAX_PAGE_COUNT)
        .map_err(sqlite_error)?;
    validate_sqlite_sidecars(path, false)?;
    Ok(connection)
}

pub(super) fn open_reader(path: &Path) -> io::Result<Option<Connection>> {
    validate_parent(path)?;
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
        Ok(_) => {}
    }
    validate_existing_file(path)?;
    validate_sqlite_sidecars(path, true)?;
    if has_rollback_journal(path)? {
        // Read-only SQLite cannot safely recover a hot rollback journal. Run
        // the same bounded/schema-checked writer open once, then reopen read
        // only after SQLite has completed recovery and removed the sidecar.
        drop(open_writer(path)?);
        check_database_size(path)?;
    }
    validate_sqlite_sidecars(path, false)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let connection = Connection::open_with_flags(path, flags).map_err(sqlite_error)?;
    connection
        .busy_timeout(BUSY_TIMEOUT)
        .map_err(sqlite_error)?;
    let journal_mode: String = connection
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .map_err(sqlite_error)?;
    if !journal_mode.eq_ignore_ascii_case("delete") {
        return Err(invalid_data("rotation journal is not in DELETE mode"));
    }
    connection
        .pragma_update(None, "query_only", "ON")
        .map_err(sqlite_error)?;
    Ok(Some(connection))
}
