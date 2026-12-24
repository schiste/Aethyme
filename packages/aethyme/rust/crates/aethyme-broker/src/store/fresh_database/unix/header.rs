//! Read the database header.

use super::*;

pub(super) struct Header {
    pub(super) floor: Option<i64>,
    pub(super) binding: Option<RepositoryWorktreeBinding>,
}

pub(super) fn read_header(paths: &DbPaths) -> Result<Header, BrokerError> {
    verify_parent(paths)?;
    check_existing_sidecars(paths, &paths.final_path)?;
    let metadata = fs::symlink_metadata(&paths.final_path)
        .map_err(|source| io_error(&paths.final_path, source))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(refusal(
            "existing broker database is not a regular non-symlink file",
        ));
    }
    let connection = Connection::open_with_flags(
        &paths.final_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    crate::db_busy::install_handler(&connection, &paths.final_path)?;
    connection.pragma_update(None, "query_only", true)?;
    let version = read_version_if_present(&connection)?;
    if version != crate::SCHEMA_VERSION {
        return Ok(Header {
            floor: None,
            binding: None,
        });
    }
    let floor = read_compatibility_floor(&connection)?;
    let store = BrokerStore {
        conn: connection,
        path: paths.final_path.clone(),
        _snapshot_dir: None,
        binding_scope: Some(paths.binding_scope.clone()),
    };
    let binding = store.repository_worktree_binding_optional()?;
    Ok(Header { floor, binding })
}

fn read_version_if_present(connection: &Connection) -> Result<i64, BrokerError> {
    let meta_exists: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if meta_exists.is_none() {
        return Ok(0);
    }
    strict_schema_version(connection)
}
