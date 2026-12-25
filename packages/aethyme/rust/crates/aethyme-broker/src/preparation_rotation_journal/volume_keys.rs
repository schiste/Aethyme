//! The volume keys recorded for a root.

use super::*;

/// Record that `cache_root` was seen under `filesystem_key` on the volume
/// `volume_uuid`. Returns whether the row is now durable. A row already
/// holding exactly this key and UUID is left as it is: a sweep re-proving the
/// same volume every pass writes nothing. Unprotected keys are pruned first
/// ([`prune_unprotected_volume_keys`]); keys a pending debt may still need
/// stop at [`MAX_PROTECTED_VOLUME_KEYS`] per cache root and UUID, past which
/// the key is refused (`Ok(false)`) and the recovery that needed it refuses.
/// They are trimmed once their debt completes or its binding is forgotten.
pub(crate) fn record_volume_key(
    resource_db: &Path,
    cache_root: &Path,
    filesystem_key: &str,
    volume_uuid: [u8; 16],
) -> io::Result<bool> {
    let root = root_path_bytes(cache_root)?;
    if !(3..=160).contains(&filesystem_key.len()) || volume_uuid.iter().all(|byte| *byte == 0) {
        return Err(invalid_input("rotation volume key is invalid"));
    }
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    transaction
        .execute_batch(VOLUME_KEY_TABLE)
        .map_err(sqlite_error)?;
    transaction
        .execute_batch(DEBT_VOLUME_TABLE)
        .map_err(sqlite_error)?;
    let unchanged: Option<i64> = transaction
        .query_row(
            "SELECT 1 FROM rotation_volume_key \
             WHERE root_path=?1 AND filesystem_key=?2 AND volume_uuid=?3",
            params![root, filesystem_key, volume_uuid.to_vec()],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_error)?;
    if unchanged.is_some() {
        // Nothing to record; the transaction is dropped without a write.
        return Ok(true);
    }
    transaction
        .execute(
            "DELETE FROM rotation_volume_key \
             WHERE root_path NOT IN (SELECT root_path FROM rotation_root)",
            [],
        )
        .map_err(sqlite_error)?;
    // Unprotected keys are trimmed first, so only keys a pending debt may
    // still need can ever reach the cap.
    prune_unprotected_volume_keys(&transaction, root, None)?;
    let group: i64 = transaction
        .query_row(
            "SELECT count(*) FROM rotation_volume_key \
             WHERE root_path=?1 AND volume_uuid=?2 AND filesystem_key<>?3",
            params![root, volume_uuid.to_vec(), filesystem_key],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    if group >= MAX_PROTECTED_VOLUME_KEYS {
        crate::phase_telemetry::add(
            "preparation_rotation_volume_key_cap_reached",
            Duration::ZERO,
        );
        return Ok(false);
    }
    transaction
        .execute(
            "INSERT OR REPLACE INTO rotation_volume_key(root_path, filesystem_key, volume_uuid, \
             recorded_at_ms) VALUES (?1, ?2, ?3, ?4)",
            params![root, filesystem_key, volume_uuid.to_vec(), now_ms()],
        )
        .map_err(sqlite_error)?;
    // Trim unprotected keys again, never the one just written.
    prune_unprotected_volume_keys(&transaction, root, Some(filesystem_key))?;
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)?;
    Ok(true)
}

/// The filesystem keys recorded for `cache_root` under exactly `volume_uuid`.
pub(crate) fn volume_keys(
    resource_db: &Path,
    cache_root: &Path,
    volume_uuid: [u8; 16],
) -> io::Result<Vec<String>> {
    let root = root_path_bytes(cache_root)?;
    let path = path_for_resource_db(resource_db)?;
    let Some(connection) = open_reader(&path)? else {
        return Ok(Vec::new());
    };
    if !ensure_schema(&connection, false)? || !table_exists(&connection, "rotation_volume_key")? {
        return Ok(Vec::new());
    }
    let mut statement = connection
        .prepare(
            "SELECT filesystem_key FROM rotation_volume_key \
             WHERE root_path=?1 AND volume_uuid=?2 ORDER BY recorded_at_ms DESC LIMIT ?3",
        )
        .map_err(sqlite_error)?;
    let keys = statement
        .query_map(
            params![root, volume_uuid.to_vec(), MAX_PROTECTED_VOLUME_KEYS],
            |row| row.get::<_, String>(0),
        )
        .map_err(sqlite_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sqlite_error)?;
    Ok(keys)
}
