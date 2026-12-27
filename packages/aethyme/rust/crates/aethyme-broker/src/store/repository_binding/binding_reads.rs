//! Read and validate the stored binding.

use super::*;

pub(super) fn read_repository_worktree_binding(
    conn: &Connection,
    scope: Option<&super::super::repository_identity::RepositoryBindingScope>,
) -> Result<RepositoryWorktreeBinding, BrokerError> {
    read_repository_worktree_binding_optional(conn, scope)?
        .ok_or_else(|| invalid_binding("repository binding row is absent"))
}

pub(super) fn read_repository_worktree_binding_optional(
    conn: &Connection,
    scope: Option<&super::super::repository_identity::RepositoryBindingScope>,
) -> Result<Option<RepositoryWorktreeBinding>, BrokerError> {
    let Some(binding_id) = resolve_repository_binding_id(conn, scope)? else {
        return Ok(None);
    };
    let repository_uuid: Option<String> = conn.query_row(
        "SELECT repository_uuid FROM repository_worktree_binding WHERE binding_id = ?1",
        [binding_id],
        |row| row.get(0),
    )?;
    let raw = conn
        .query_row(
            "SELECT record_schema_version,
                    CASE WHEN length(state) <= 64 THEN state ELSE '' END,
                    CASE WHEN origin IS NULL THEN NULL
                         WHEN length(origin) <= 16 THEN origin ELSE '' END,
                    CASE WHEN path_encoding IS NULL THEN NULL
                         WHEN length(path_encoding) <= 32 THEN path_encoding ELSE '' END,
                    CASE WHEN repository_root IS NULL THEN NULL
                         WHEN length(repository_root) <= 16384 THEN repository_root ELSE X'00' END,
                    CASE WHEN git_common_dir IS NULL THEN NULL
                         WHEN length(git_common_dir) <= 16384 THEN git_common_dir ELSE X'00' END,
                    CASE WHEN repository_key IS NULL THEN NULL
                         WHEN length(repository_key) <= 1024 THEN repository_key ELSE '' END,
                    CASE WHEN broker_db_path IS NULL THEN NULL
                         WHEN length(broker_db_path) <= 16384 THEN broker_db_path ELSE X'00' END,
                    CASE WHEN bootstrap_nonce IS NULL THEN NULL
                         WHEN length(bootstrap_nonce) <= 128 THEN bootstrap_nonce ELSE '' END,
                    CASE WHEN worktree_root IS NULL THEN NULL
                         WHEN length(worktree_root) <= 16384 THEN worktree_root ELSE X'00' END,
                    CASE WHEN root_layout IS NULL THEN NULL
                         WHEN length(root_layout) <= 32 THEN root_layout ELSE '' END,
                    CASE WHEN root_source IS NULL THEN NULL
                         WHEN length(root_source) <= 32 THEN root_source ELSE '' END,
                    CASE WHEN reservation_digest IS NULL THEN NULL
                         WHEN length(reservation_digest) <= 64 THEN reservation_digest ELSE '' END,
                    CASE WHEN parent_identity_json IS NULL THEN NULL
                         WHEN length(parent_identity_json) <= 4096 THEN parent_identity_json ELSE '' END,
                    CASE WHEN worktree_identity_json IS NULL
                         THEN NULL WHEN length(worktree_identity_json) <= 4096
                         THEN worktree_identity_json ELSE '' END,
                    updated_at_ms
             FROM repository_worktree_binding WHERE binding_id = ?1",
            [binding_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<Vec<u8>>>(4)?,
                    row.get::<_, Option<Vec<u8>>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<Vec<u8>>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<Vec<u8>>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, Option<String>>(14)?,
                    row.get::<_, i64>(15)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| invalid_binding("selected repository binding row disappeared"))?;
    let (
        record_schema_version,
        state,
        origin,
        path_encoding,
        repository_root,
        git_common_dir,
        repository_key,
        broker_db_path,
        bootstrap_nonce,
        worktree_root,
        root_layout,
        root_source,
        reservation_digest,
        parent_identity_json,
        worktree_identity_json,
        updated_at_ms,
    ) = raw;
    if record_schema_version != BINDING_RECORD_SCHEMA_VERSION {
        return Err(invalid_binding(format!(
            "record schema {record_schema_version} is unsupported"
        )));
    }
    let encoding = path_encoding.as_deref();
    let record = RepositoryWorktreeBinding {
        binding_id,
        repository_uuid,
        state: RepositoryWorktreeBindingState::parse(&state)?,
        origin: origin
            .as_deref()
            .map(RepositoryWorktreeBindingOrigin::parse)
            .transpose()?,
        repository_root: decode_optional_path(repository_root, encoding)?,
        git_common_dir: decode_optional_path(git_common_dir, encoding)?,
        repository_key,
        broker_db_path: decode_optional_path(broker_db_path, encoding)?,
        bootstrap_nonce,
        worktree_root: decode_optional_path(worktree_root, encoding)?,
        root_layout: root_layout
            .as_deref()
            .map(RepositoryWorktreeRootLayout::parse)
            .transpose()?,
        root_source: root_source.as_deref().map(parse_root_source).transpose()?,
        reservation_digest,
        parent_identity_json,
        worktree_identity_json,
        updated_at_ms,
    };
    validate_binding_record(&record, encoding)?;
    if let Some(scope) = scope {
        validate_binding_scope(&record, scope)?;
    }
    let floor = read_min_compatible_schema_floor(conn)?;
    let required_floor = if record.state == RepositoryWorktreeBindingState::LegacyUnbound {
        crate::schema::MIN_COMPATIBLE_SCHEMA
    } else {
        54
    };
    if floor < required_floor {
        return Err(invalid_binding(format!(
            "compatibility floor {floor} is below {required_floor} for state {}",
            record.state.as_str()
        )));
    }
    Ok(Some(record))
}

fn validate_binding_scope(
    record: &RepositoryWorktreeBinding,
    scope: &super::super::repository_identity::RepositoryBindingScope,
) -> Result<(), BrokerError> {
    for (actual, expected, field) in [
        (
            record.repository_root.as_deref(),
            Some(scope.repository_root.as_path()),
            "repository root",
        ),
        (
            record.git_common_dir.as_deref(),
            Some(scope.git_common_dir.as_path()),
            "Git common directory",
        ),
        (
            record.broker_db_path.as_deref(),
            Some(scope.broker_db_path.as_path()),
            "broker database path",
        ),
    ] {
        if let Some(actual) = actual
            && Some(actual) != expected
        {
            return Err(invalid_binding(format!(
                "stored {field} differs from the opened repository"
            )));
        }
    }
    if let Some(actual) = record.repository_key.as_deref()
        && actual != scope.repository_key
    {
        return Err(invalid_binding(
            "stored repository key differs from the opened repository",
        ));
    }
    match (
        record.repository_uuid.as_deref(),
        scope.repository_uuid.as_deref(),
    ) {
        (Some(actual), Some(expected)) if actual == expected => {}
        (Some(_), _) => {
            return Err(invalid_binding(
                "stored repository UUID is missing or differs from the Git marker",
            ));
        }
        (None, Some(_)) if record.state == RepositoryWorktreeBindingState::Bound => {
            return Err(invalid_binding(
                "bound repository record has no stable UUID",
            ));
        }
        _ => {}
    }
    Ok(())
}

fn read_min_compatible_schema_floor(conn: &Connection) -> Result<i64, BrokerError> {
    let value = conn
        .query_row(
            "SELECT CASE WHEN length(value) <= 32 THEN value ELSE '' END
             FROM meta WHERE key = 'min_compatible_schema'",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .ok_or_else(|| invalid_binding("compatibility floor is absent".to_owned()))?;
    value
        .parse::<i64>()
        .map_err(|_| invalid_binding("compatibility floor is malformed".to_owned()))
}
