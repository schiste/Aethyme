//! Observing a fresh registry under its lock.

use super::*;

pub(super) fn observe_fresh_root_registry_locked(
    host_operation_database: &Path,
    root: &Path,
    expected_marker: &WorktreeRootMarker,
    expected_source: WorktreeRootSource,
) -> io::Result<FreshRootRegistryObservation> {
    #[cfg(not(unix))]
    return Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "fresh-root recovery requires Unix no-follow filesystem identity checks",
    ));

    #[cfg(unix)]
    {
        let directory = registry_directory(host_operation_database)?;
        let database_path = registry_path(host_operation_database)?;
        let lock_path = database_path.with_extension("lock");
        let mut observation = FreshRootRegistryObservation {
            host_operation_database: host_operation_database.to_path_buf(),
            registry_directory: directory.clone(),
            database_path: database_path.clone(),
            lock_path: lock_path.clone(),
            directory_identity: None,
            database_identity: None,
            lock_identity: None,
            directory_entries: Vec::new(),
            state: FreshRootRegistryState::MissingDatabase,
            schema_version: None,
            journal_mode: None,
            integrity_check: None,
            row_count: None,
            target_payload: None,
            prune_cursor: None,
        };
        let directory_metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let database_exists = match fs::symlink_metadata(&database_path) {
                    Ok(_) => true,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                    Err(error) => return Err(error),
                };
                let lock_exists = match fs::symlink_metadata(&lock_path) {
                    Ok(_) => true,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                    Err(error) => return Err(error),
                };
                if database_exists || lock_exists {
                    return Err(invalid("registry artifacts exist without their directory"));
                }
                match fs::symlink_metadata(&directory) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Ok(_) => {
                        return Err(invalid(
                            "worktree registry directory appeared during inspection",
                        ));
                    }
                    Err(error) => return Err(error),
                }
                return Ok(observation);
            }
            Err(error) => return Err(error),
        };
        validate_recovery_registry_directory(&directory, &directory_metadata)?;
        observation.directory_identity = Some(recovery_artifact_identity(&directory_metadata));
        let mut entries = Vec::new();
        for entry in fs::read_dir(&directory)? {
            if entries.len() >= 8 {
                return Err(invalid(
                    "registry recovery directory exceeds its entry limit",
                ));
            }
            let entry = entry?;
            let name = entry.file_name();
            let text = name
                .to_str()
                .ok_or_else(|| invalid("registry recovery entry name is not UTF-8"))?
                .to_owned();
            if !matches!(text.as_str(), "registry.sqlite3" | RECOVERY_LOCK_NAME) {
                return Err(invalid(format!(
                    "unexpected worktree registry artifact {text:?}; preserve it for operator review"
                )));
            }
            let kind = entry.file_type()?;
            if kind.is_symlink() || !kind.is_file() {
                return Err(invalid(format!(
                    "worktree registry artifact {text:?} is not a regular file"
                )));
            }
            entries.push(text);
        }
        entries.sort();
        observation.directory_entries = entries;

        let lock_metadata = match fs::symlink_metadata(&lock_path) {
            Ok(metadata) => {
                validate_recovery_regular_file(&lock_path, &metadata, true)?;
                Some(metadata)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        observation.lock_identity = lock_metadata.as_ref().map(recovery_artifact_identity);
        let database_metadata = match fs::symlink_metadata(&database_path) {
            Ok(metadata) => {
                validate_recovery_regular_file(&database_path, &metadata, false)?;
                if metadata.len() == 0 || metadata.len() > MAX_RECOVERY_REGISTRY_BYTES {
                    return Err(invalid(
                        "worktree registry database size is outside its recovery bound",
                    ));
                }
                if lock_metadata.is_none() {
                    return Err(invalid("existing registry database has no recovery lock"));
                }
                Some(metadata)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let Some(database_metadata) = database_metadata else {
            let directory_after = fs::symlink_metadata(&directory)?;
            if recovery_artifact_identity(&directory_after)
                != recovery_artifact_identity(&directory_metadata)
            {
                return Err(invalid(
                    "worktree registry directory identity changed during inspection",
                ));
            }
            let lock_after = match fs::symlink_metadata(&lock_path) {
                Ok(metadata) => Some(metadata),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            if lock_after.as_ref().map(recovery_artifact_identity)
                != lock_metadata.as_ref().map(recovery_artifact_identity)
            {
                return Err(invalid(
                    "worktree registry lock identity changed during inspection",
                ));
            }
            match fs::symlink_metadata(&database_path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Ok(_) => {
                    return Err(invalid(
                        "worktree registry database appeared during inspection",
                    ));
                }
                Err(error) => return Err(error),
            }
            return Ok(observation);
        };
        observation.database_identity = Some(recovery_artifact_identity(&database_metadata));
        let open_path = fs::canonicalize(&directory)?.join("registry.sqlite3");
        let connection = Connection::open_with_flags(
            &open_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(invalid)?;
        connection
            .busy_timeout(REGISTRY_BUSY_TIMEOUT)
            .map_err(invalid)?;
        let version: u32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(invalid)?;
        if version != 1 {
            return Err(invalid(format!(
                "worktree registry schema version {version} is unsupported; preserve the database"
            )));
        }
        validate_recovery_registry_schema(&connection)?;
        let journal_mode: String = connection
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .map_err(invalid)?;
        if !journal_mode.eq_ignore_ascii_case("delete") {
            return Err(invalid(format!(
                "worktree registry journal mode {journal_mode:?} is unsupported for recovery"
            )));
        }
        let mut integrity = connection
            .prepare("PRAGMA integrity_check")
            .map_err(invalid)?;
        let mut rows = integrity.query([]).map_err(invalid)?;
        let first = rows
            .next()
            .map_err(invalid)?
            .ok_or_else(|| invalid("worktree registry integrity check returned no result"))?;
        let integrity_result: String = first.get(0).map_err(invalid)?;
        if integrity_result != "ok" || rows.next().map_err(invalid)?.is_some() {
            return Err(invalid(
                "worktree registry integrity check did not return only ok",
            ));
        }
        drop(rows);
        drop(integrity);
        let row_count: i64 = connection
            .query_row("SELECT count(*) FROM roots", [], |row| row.get(0))
            .map_err(invalid)?;
        let row_count = usize::try_from(row_count)
            .map_err(|_| invalid("worktree registry row count is invalid"))?;
        if row_count > MAX_RECORDS {
            return Err(invalid(
                "worktree registry exceeds its supported record limit",
            ));
        }
        let prune_cursor: Option<String> = connection
            .query_row(
                "SELECT value FROM registry_meta WHERE key='prune_cursor'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(invalid)?;
        let mut meta = connection
            .prepare("SELECT key,value FROM registry_meta ORDER BY key")
            .map_err(invalid)?;
        let meta_rows = meta
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(invalid)?;
        let mut meta_count = 0;
        for row in meta_rows {
            let (key, value) = row.map_err(invalid)?;
            meta_count += 1;
            if key != "prune_cursor" || value.len() > 64 {
                return Err(invalid("worktree registry contains unknown metadata"));
            }
            if !value.is_empty()
                && (value.len() != 64
                    || !value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
            {
                return Err(invalid("worktree registry prune cursor is malformed"));
            }
        }
        if meta_count > 1 {
            return Err(invalid("worktree registry contains duplicate metadata"));
        }
        let key = record_key(root);
        let target_payload: Option<String> = connection
            .query_row(
                "SELECT payload FROM roots WHERE key=?1",
                [key.as_str()],
                |row| row.get(0),
            )
            .optional()
            .map_err(invalid)?;
        if let Some(payload) = &target_payload {
            if payload.len() > MAX_RECORD_BYTES {
                return Err(invalid("target root registry row exceeds its byte bound"));
            }
            let record = decode(&key, payload)?;
            if record.root != root
                || record.repository_key != expected_marker.repository_key
                || record.repository_root != expected_marker.repository_root
                || record.source != expected_source
            {
                return Err(invalid(
                    "target registry row conflicts with the reserved root",
                ));
            }
            marker_owner_matches(&record, &read_marker(root)?)?;
            validate_retained_registration(root, payload)?;
            observation.state = FreshRootRegistryState::ExactTargetRow;
        } else {
            observation.state = FreshRootRegistryState::ExistingNoTargetRow;
        }
        observation.schema_version = Some(version);
        observation.journal_mode = Some(journal_mode);
        observation.integrity_check = Some(integrity_result);
        observation.row_count = Some(row_count);
        observation.target_payload = target_payload;
        observation.prune_cursor = prune_cursor;
        let after = fs::symlink_metadata(&database_path)?;
        if recovery_artifact_identity(&after) != recovery_artifact_identity(&database_metadata) {
            return Err(invalid(
                "worktree registry database identity changed during inspection",
            ));
        }
        let directory_after = fs::symlink_metadata(&directory)?;
        if recovery_artifact_identity(&directory_after)
            != recovery_artifact_identity(&directory_metadata)
        {
            return Err(invalid(
                "worktree registry directory identity changed during inspection",
            ));
        }
        let lock_after = match fs::symlink_metadata(&lock_path) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if lock_after.as_ref().map(recovery_artifact_identity)
            != lock_metadata.as_ref().map(recovery_artifact_identity)
        {
            return Err(invalid(
                "worktree registry lock identity changed during inspection",
            ));
        }
        Ok(observation)
    }
}
