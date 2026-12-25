//! Publishing debt into the journal.

use super::*;

/// Derive a private, stable journal path from the exact captured resource DB
/// path. The hash avoids disclosing host paths in filenames while keeping
/// distinct captured databases in separate recovery domains.
pub(crate) fn path_for_resource_db(resource_db: &Path) -> io::Result<PathBuf> {
    let bytes = resource_db.as_os_str().as_bytes();
    if !resource_db.is_absolute() || bytes.is_empty() || bytes.len() > MAX_ROOT_BYTES {
        return Err(invalid_input("captured host resource DB path is invalid"));
    }
    let parent = resource_db
        .parent()
        .ok_or_else(|| invalid_input("captured host resource DB has no parent"))?;
    Ok(parent.join(format!(
        ".aethyme-preparation-rotation-{:x}.sqlite3",
        Sha256::digest(bytes)
    )))
}

/// Publish the exact debt bytes and bump the durable generation in one FULL
/// synchronous SQLite transaction. This must finish before the in-cache
/// witness is written or the original store is renamed.
pub(crate) fn publish(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    payload: &[u8],
) -> io::Result<()> {
    publish_with_protocol(
        resource_db,
        cache_root,
        root_identity,
        repository,
        payload,
        3,
    )
}

/// Recreate a missing external row from an already-published legacy in-cache
/// witness. The row remains protocol 2 until a verified fresh-store proof is
/// adopted; this prevents a migrated/legacy transition from being treated as
/// a transaction that is known to have staged its replacement.
pub(crate) fn publish_legacy(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    payload: &[u8],
) -> io::Result<()> {
    publish_with_protocol(
        resource_db,
        cache_root,
        root_identity,
        repository,
        payload,
        2,
    )
}

fn publish_with_protocol(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    payload: &[u8],
    protocol_version: i64,
) -> io::Result<()> {
    validate_inputs(cache_root, root_identity, repository, payload)?;
    if !matches!(protocol_version, 2 | 3) {
        return Err(invalid_input("rotation protocol version is invalid"));
    }
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let root = cache_root.as_os_str().as_bytes();
    let generation = ensure_root(&transaction, root, root_identity)?;
    let existing: Option<Vec<u8>> = transaction
        .query_row(
            "SELECT payload FROM rotation_debt WHERE root_path=?1 AND repository=?2",
            params![root, repository],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_error)?;
    if let Some(existing) = existing {
        if existing != payload {
            return Err(invalid_data(
                "a different rotation debt is already journaled for this repository",
            ));
        }
        transaction.commit().map_err(sqlite_error)?;
        return check_database_size(&path);
    }
    let count: i64 = transaction
        .query_row("SELECT count(*) FROM rotation_debt", [], |row| row.get(0))
        .map_err(sqlite_error)?;
    if count >= MAX_DEBT_ROWS {
        return Err(invalid_data("rotation debt journal row cap is reached"));
    }
    let next_generation = generation
        .checked_add(1)
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or_else(|| invalid_data("rotation debt generation is exhausted"))?;
    transaction
        .execute(
            "INSERT INTO rotation_debt(\
                root_path, repository, payload, protocol_version, fresh_store_identity\
             ) VALUES (?1, ?2, ?3, ?4, NULL)",
            params![root, repository, payload, protocol_version],
        )
        .map_err(sqlite_error)?;
    transaction
        .execute(
            "UPDATE rotation_root SET generation=?2 WHERE root_path=?1",
            params![root, next_generation as i64],
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)
}
