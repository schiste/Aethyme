//! Persisting and reading associations.

use super::*;

pub(super) fn persist_confirmed_association(
    store: &mut CollaborationStore,
    descriptor: &ProjectAssociationDescriptor,
    record_id: &RecordId,
    object_digest: ObjectDigest,
) -> Result<&'static str, Failure> {
    if store.schema_version() < 31 {
        return Err(Failure::refused(
            "association_schema_unavailable",
            "the local project store lacks the project association schema",
            "upgrade the local project store before confirming an association",
        ));
    }
    let transaction = store
        .connection()
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(sqlite)?;
    let existing: Option<(String, String)> = transaction
        .query_row(
            "SELECT association_object_sha256,status FROM local_project_associations
             WHERE association_record_id=?1",
            [record_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sqlite)?;
    let digest_text = object_digest.hex();
    if let Some((existing_digest, status)) = existing {
        if existing_digest != digest_text {
            return Err(Failure::domain(
                "association_corrupt",
                "record ID is indexed to a different canonical object".into(),
            ));
        }
        if status == "confirmed" {
            transaction.commit().map_err(sqlite)?;
            return Ok("already_confirmed");
        }
        return Err(Failure::refused(
            "association_revoked",
            "this exact association proposal was already revoked and cannot be reactivated",
            REPROPOSE_NEXT,
        ));
    }
    let active_count: i64 = transaction
        .query_row(
            "SELECT count(*) FROM local_project_associations
             WHERE status='confirmed' AND (
                 (local_project_id=?1 AND peer_project_id=?2) OR
                 (local_project_id=?2 AND peer_project_id=?1))",
            rusqlite::params![
                descriptor.local_project_id().as_str(),
                descriptor.peer_project_id().as_str()
            ],
            |row| row.get(0),
        )
        .map_err(sqlite)?;
    if active_count != 0 {
        return Err(Failure::refused(
            "association_conflict",
            "this unordered project pair already has an active association in the invoking store",
            "revoke the existing local association before confirming a replacement",
        ));
    }
    let confirmed_ms = now_ms()?;
    transaction
        .execute(
            "INSERT INTO local_project_associations
             (association_record_id,association_object_sha256,local_project_key,local_project_id,peer_project_id,
              local_descriptor_record_id,peer_descriptor_record_id,peer_project_key,status,
              confirmed_ms,revoked_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'confirmed',?9,NULL)",
            rusqlite::params![
                record_id.as_str(),
                digest_text,
                descriptor.local_project_key(),
                descriptor.local_project_id().as_str(),
                descriptor.peer_project_id().as_str(),
                descriptor.local_descriptor_record_id().as_str(),
                descriptor.peer_descriptor_record_id().as_str(),
                descriptor.peer_project_key(),
                confirmed_ms,
            ],
        )
        .map_err(sqlite)?;
    transaction.commit().map_err(sqlite)?;
    Ok("confirmed")
}

pub(super) fn read_working_association(worktree: &Path) -> Result<Vec<u8>, Failure> {
    let directory = worktree.join(".aethyme");
    let metadata = std::fs::symlink_metadata(&directory)
        .map_err(|error| Failure::domain("io", format!("{}: {error}", directory.display())))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(Failure::refused(
            "symlinked_config",
            "the .aethyme directory must be a real directory",
            CONFIRM_NEXT,
        ));
    }
    let path = worktree.join(PROJECT_ASSOCIATION_PATH);
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = options.open(&path).map_err(|error| {
        Failure::refused(
            "association_missing",
            format!("{}: {error}", path.display()),
            CONFIRM_NEXT,
        )
    })?;
    if !file
        .metadata()
        .map_err(|error| Failure::domain("io", error.to_string()))?
        .is_file()
    {
        return Err(Failure::refused(
            "invalid_association_file",
            "the association proposal must be a regular file",
            CONFIRM_NEXT,
        ));
    }
    let mut bytes = Vec::new();
    file.take((MAX_PROJECT_ASSOCIATION_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| Failure::domain("io", error.to_string()))?;
    if bytes.len() > MAX_PROJECT_ASSOCIATION_BYTES {
        return Err(Failure::refused(
            "association_too_large",
            "the association proposal exceeds its byte limit",
            CONFIRM_NEXT,
        ));
    }
    Ok(bytes)
}

pub(super) fn write_association_descriptor(
    worktree: &Path,
    bytes: &[u8],
) -> Result<PathBuf, Failure> {
    if bytes.len() > MAX_PROJECT_ASSOCIATION_BYTES {
        return Err(Failure::refused(
            "association_too_large",
            "the association proposal exceeds its byte limit",
            CONFIRM_NEXT,
        ));
    }
    let directory = worktree.join(".aethyme");
    let metadata = std::fs::symlink_metadata(&directory)
        .map_err(|error| Failure::domain("io", format!("{}: {error}", directory.display())))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(Failure::refused(
            "symlinked_config",
            "the .aethyme directory must be a real directory",
            CONFIRM_NEXT,
        ));
    }
    let path = worktree.join(PROJECT_ASSOCIATION_PATH);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let mut file = options.open(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            Failure::refused("association_exists", format!("{} already exists; association propose never replaces it", path.display()), "inspect and explicitly remove or move the existing proposal before proposing another")
        } else {
            Failure::domain("io", format!("{}: {error}", path.display()))
        }
    })?;
    use std::io::Write;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| Failure::domain("io", format!("{}: {error}", path.display())))?;
    std::fs::File::open(&directory)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| Failure::domain("io", format!("{}: {error}", directory.display())))?;
    Ok(path)
}
