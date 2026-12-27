//! Create and initialize the staged database.

use super::*;

pub(super) fn capture_identity_base(
    repo_root: &Path,
    physical_db_path: &Path,
) -> Result<IdentityBase, BrokerError> {
    let repository_root =
        fs::canonicalize(repo_root).map_err(|source| io_error(repo_root, source))?;
    let repo = crate::git::GitRepo::discover(&repository_root).map_err(|error| {
        refusal(format!(
            "could not capture repository Git identity: {error}"
        ))
    })?;
    let repository_root =
        fs::canonicalize(repo.main_root().map_err(|error| {
            refusal(format!("could not resolve main repository root: {error}"))
        })?)
        .map_err(|source| io_error(&repository_root, source))?;
    let git_common_dir =
        fs::canonicalize(repo.git_common_dir().map_err(|error| {
            refusal(format!("could not capture Git common directory: {error}"))
        })?)
        .map_err(|source| io_error(&repository_root, source))?;
    let repository_key = crate::host_state::repository_key(&repository_root, Some(&git_common_dir));
    Ok(IdentityBase {
        repository_root,
        git_common_dir,
        repository_key,
        broker_db_path: physical_db_path.to_path_buf(),
    })
}

pub(super) fn fresh_nonce(path: &Path) -> Result<String, BrokerError> {
    let mut bytes = [0u8; 32];
    let mut random = File::open("/dev/urandom").map_err(|source| io_error(path, source))?;
    random
        .read_exact(&mut bytes)
        .map_err(|source| io_error(path, source))?;
    let mut value = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut value, "{byte:02x}")
            .map_err(|_| refusal("could not format bootstrap nonce"))?;
    }
    Ok(value)
}

pub(super) fn create_and_initialize_stage(
    paths: &DbPaths,
    identity: &RepositoryRootIdentity,
) -> Result<FileIdentity, BrokerError> {
    verify_parent(paths)?;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK);
    let stage_file = options
        .open(&paths.stage_path)
        .map_err(|source| io_error(&paths.stage_path, source))?;
    let stage_metadata = stage_file
        .metadata()
        .map_err(|source| io_error(&paths.stage_path, source))?;
    let stage_identity = checked_private_file(&stage_metadata, 1, "fresh database stage")?;
    verify_named_file(&paths.stage_path, stage_identity, 1, "fresh database stage")?;
    sync_directory(&paths.parent_path, paths.parent_identity)?;

    let connection = Connection::open_with_flags(
        &paths.stage_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    connection.busy_timeout(FRESH_DATABASE_BUSY_TIMEOUT)?;
    // Only settable while the file is empty: lets the retention lane
    // return deleted pages in small steps instead of a full VACUUM.
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    connection.pragma_update(None, "journal_mode", "DELETE")?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let page_size: i64 = connection.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    if page_size <= 0 {
        return Err(refusal("fresh database has an invalid SQLite page size"));
    }
    let max_pages = i64::try_from(FRESH_DATABASE_MAX_BYTES / page_size as u64)
        .map_err(|_| refusal("fresh database page limit is invalid"))?;
    connection.pragma_update(None, "max_page_count", max_pages)?;
    let configured_max: i64 =
        connection.query_row("PRAGMA max_page_count", [], |row| row.get(0))?;
    if configured_max > max_pages {
        return Err(refusal("SQLite did not retain the fresh database page cap"));
    }

    schema::migrate(&connection)?;
    ensure_page_bound(&connection)?;
    ensure_file_size(&paths.stage_path)?;

    let mut store = BrokerStore {
        conn: connection,
        path: paths.stage_path.clone(),
        _snapshot_dir: None,
        binding_scope: Some(paths.binding_scope.clone()),
    };
    let permit = super::super::super::open::fresh_database_stage_permit();
    store.initialize_fresh_repository_worktree_binding(&permit, identity)?;
    ensure_page_bound(&store.conn)?;
    ensure_file_size(&paths.stage_path)?;
    drop(store);

    stage_file
        .sync_all()
        .map_err(|source| io_error(&paths.stage_path, source))?;
    verify_parent(paths)?;
    verify_named_file(&paths.stage_path, stage_identity, 1, "fresh database stage")?;
    check_sidecars(&paths.stage_path, false)?;
    Ok(stage_identity)
}
