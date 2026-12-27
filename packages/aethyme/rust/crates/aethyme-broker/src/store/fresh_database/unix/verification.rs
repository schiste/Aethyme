//! Verify a database before use.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum DatabaseProof {
    UnpublishedStage,
    PublishedStageLink { expected_links: u64 },
    PublishedUnbound { expected_links: u64 },
    PublishedIdentityOnly { expected_links: u64 },
    PublishedLegacyBound { expected_links: u64 },
}

pub(super) struct VerifiedDatabase {
    pub(super) identity: VerifiedRepositoryIdentity,
    pub(super) inode: FileIdentity,
}

pub(super) fn verify_database(
    paths: &DbPaths,
    db_path: &Path,
    base: &IdentityBase,
    proof: DatabaseProof,
) -> Result<VerifiedDatabase, BrokerError> {
    verify_parent(paths)?;
    let (expected_links, is_stage, integrity, cap, existing_sidecars, legacy_bound) = match proof {
        DatabaseProof::UnpublishedStage => (1, true, true, true, false, false),
        DatabaseProof::PublishedStageLink { expected_links } => {
            (expected_links, true, true, true, false, false)
        }
        DatabaseProof::PublishedUnbound { expected_links } => {
            let stage_linked = expected_links == 2;
            (
                expected_links,
                stage_linked,
                true,
                stage_linked,
                !stage_linked,
                false,
            )
        }
        DatabaseProof::PublishedIdentityOnly { expected_links } => {
            (expected_links, false, false, false, true, false)
        }
        DatabaseProof::PublishedLegacyBound { expected_links } => {
            (expected_links, false, false, false, true, true)
        }
    };
    if existing_sidecars {
        check_existing_sidecars(paths, db_path)?;
    } else if is_stage {
        check_sidecars(db_path, false)?;
    }
    let (file, inode) = if legacy_bound {
        open_legacy_regular(db_path, expected_links, "legacy repository database")?
    } else {
        open_private_regular(db_path, expected_links, "fresh repository database")?
    };
    let before = file.metadata_snapshot(db_path, "broker database")?;
    if cap && before.byte_len() > FRESH_DATABASE_MAX_BYTES {
        return Err(refusal("fresh database stage exceeds the 64 MiB cap"));
    }

    let connection = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    crate::db_busy::install_handler(&connection, db_path)?;
    connection.pragma_update(None, "query_only", true)?;
    let version = strict_schema_version(&connection)?;
    if version != crate::SCHEMA_VERSION {
        return Err(refusal(format!(
            "fresh database schema is {version}, expected {}",
            crate::SCHEMA_VERSION
        )));
    }
    let floor = strict_compatibility_floor(&connection)?;
    let expected_floor = crate::schema::MIN_COMPATIBLE_SCHEMA.max(54);
    if floor != expected_floor {
        return Err(refusal(format!(
            "fresh database compatibility floor is {floor}, expected {expected_floor}"
        )));
    }
    let journal_mode: String = connection.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if is_stage && !journal_mode.eq_ignore_ascii_case("delete") {
        return Err(refusal("fresh stage is not in SQLite DELETE journal mode"));
    }
    if cap {
        ensure_page_bound(&connection)?;
    }
    let store = BrokerStore {
        conn: connection,
        path: db_path.to_path_buf(),
        _snapshot_dir: None,
        binding_scope: Some(paths.binding_scope.clone()),
    };
    let binding = store.repository_worktree_binding()?;
    let identity = validate_binding_identity(&binding, base)?;
    match proof {
        DatabaseProof::PublishedLegacyBound { .. }
            if identity.origin != RepositoryWorktreeBindingOrigin::Legacy =>
        {
            return Err(refusal(
                "legacy database proof does not match the persisted repository origin",
            ));
        }
        DatabaseProof::PublishedIdentityOnly { .. } | DatabaseProof::PublishedStageLink { .. }
            if identity.origin != RepositoryWorktreeBindingOrigin::Fresh =>
        {
            return Err(refusal(
                "fresh database proof does not match the persisted repository origin",
            ));
        }
        _ => {}
    }
    match proof {
        DatabaseProof::UnpublishedStage
            if binding.state != RepositoryWorktreeBindingState::FreshUnbound =>
        {
            return Err(refusal("unpublished stage is not fresh_unbound"));
        }
        DatabaseProof::PublishedUnbound { .. }
            if binding.state != RepositoryWorktreeBindingState::FreshUnbound =>
        {
            return Err(refusal(
                "published fresh database is no longer fresh_unbound",
            ));
        }
        _ => {}
    }
    if integrity {
        verify_integrity(&store.conn)?;
    }
    drop(store);

    if cap {
        ensure_file_size(db_path)?;
    }
    let after = file.metadata_snapshot(db_path, "broker database")?;
    let named = if legacy_bound {
        verify_named_legacy_file(db_path, inode, expected_links, "legacy repository database")?
    } else {
        verify_named_file(db_path, inode, expected_links, "fresh repository database")?
    };
    if before.byte_len() != after.byte_len() || after.byte_len() != named.len() {
        return Err(refusal(
            "fresh database size changed during read-only verification",
        ));
    }
    verify_parent(paths)?;
    if existing_sidecars {
        check_existing_sidecars(paths, db_path)?;
    } else if is_stage {
        check_sidecars(db_path, false)?;
    }
    Ok(VerifiedDatabase { identity, inode })
}
