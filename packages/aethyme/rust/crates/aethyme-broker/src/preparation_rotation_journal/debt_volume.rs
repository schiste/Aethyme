//! Binding debt to a volume.

use super::*;

/// Read the volume binding recorded for `repository`'s latest debt under
/// `cache_root`. `None` when the journal, the table or the row is absent.
pub(crate) fn debt_volume_binding(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
) -> io::Result<Option<DebtVolumeBinding>> {
    let root = root_path_bytes(cache_root)?;
    validate_repository(repository)?;
    let path = path_for_resource_db(resource_db)?;
    let Some(connection) = open_reader(&path)? else {
        return Ok(None);
    };
    if !ensure_schema(&connection, false)? || !table_exists(&connection, "rotation_debt_volume")? {
        return Ok(None);
    }
    // payload digest, root identity, volume UUID, rule
    type BindingRow = (Vec<u8>, Vec<u8>, Vec<u8>, String);
    let row: Option<BindingRow> = connection
        .query_row(
            "SELECT payload_sha256, root_identity, volume_uuid, rule FROM rotation_debt_volume \
             WHERE root_path=?1 AND repository=?2",
            params![root, repository],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(sqlite_error)?;
    let Some((digest, root_identity, uuid, rule)) = row else {
        return Ok(None);
    };
    let (Ok(payload_sha256), Ok(volume_uuid)) = (
        <[u8; 32]>::try_from(digest.as_slice()),
        <[u8; 16]>::try_from(uuid.as_slice()),
    ) else {
        return Err(invalid_data("rotation debt volume binding is malformed"));
    };
    if volume_uuid.iter().all(|byte| *byte == 0)
        || !(1..=MAX_ROOT_IDENTITY_BYTES).contains(&root_identity.len())
        || rule.is_empty()
        || rule.len() > 64
    {
        return Err(invalid_data("rotation debt volume binding is malformed"));
    }
    Ok(Some(DebtVolumeBinding {
        payload_sha256,
        root_identity,
        volume_uuid,
        rule,
    }))
}

/// Bind `volume_uuid` to `repository`'s journaled debt under `rule`, recording
/// the cache-root identity bytes `root_identity` the debt names and the time.
/// Writes only while the debt row still holds exactly `payload`; returns
/// false, changing nothing, when it does not or when the table is full (then
/// counted as `preparation_rotation_debt_volume_binding_cap_reached`). The
/// caller proves the same-volume rule first.
pub(crate) fn bind_debt_volume(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
    root_identity: &[u8],
    volume_uuid: [u8; 16],
    rule: &str,
) -> io::Result<bool> {
    validate_inputs(cache_root, root_identity, repository, payload)?;
    if rule.is_empty() || rule.len() > 64 || volume_uuid.iter().all(|byte| *byte == 0) {
        return Err(invalid_input("rotation debt volume binding is invalid"));
    }
    let root = root_path_bytes(cache_root)?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let journaled: Option<i64> = transaction
        .query_row(
            "SELECT payload=?3 FROM rotation_debt WHERE root_path=?1 AND repository=?2",
            params![root, repository, payload],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_error)?;
    if journaled != Some(1) {
        return Ok(false);
    }
    let (written, evicted) = insert_debt_volume(
        &transaction,
        root,
        repository,
        &Sha256::digest(payload),
        root_identity,
        volume_uuid,
        rule,
    )?;
    if !written {
        return Ok(false);
    }
    transaction.commit().map_err(sqlite_error)?;
    count_evicted_bindings(evicted);
    check_database_size(&path)?;
    Ok(true)
}

/// Count bindings evicted by a transaction that has committed.
pub(super) fn count_evicted_bindings(evicted: usize) {
    for _ in 0..evicted {
        crate::phase_telemetry::add(
            "preparation_rotation_debt_volume_binding_evicted",
            Duration::ZERO,
        );
    }
}

pub(super) fn insert_debt_volume(
    transaction: &rusqlite::Transaction<'_>,
    root: &[u8],
    repository: &str,
    payload_sha256: &[u8],
    root_identity: &[u8],
    volume_uuid: [u8; 16],
    rule: &str,
) -> io::Result<(bool, usize)> {
    transaction
        .execute_batch(DEBT_VOLUME_TABLE)
        .map_err(sqlite_error)?;
    transaction
        .execute(
            "DELETE FROM rotation_debt_volume \
             WHERE root_path NOT IN (SELECT root_path FROM rotation_root)",
            [],
        )
        .map_err(sqlite_error)?;
    let rows: i64 = transaction
        .query_row(
            "SELECT count(*) FROM rotation_debt_volume \
             WHERE NOT (root_path=?1 AND repository=?2)",
            params![root, repository],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    let mut evicted = 0;
    if rows >= MAX_DEBT_VOLUME_ROWS {
        // Leaked bindings must not block new ones forever: evict the oldest
        // that no journaled debt row holds. A stage proof that still needed
        // one is then refused as unproven, never accepted.
        evicted = transaction
            .execute(
                "DELETE FROM rotation_debt_volume WHERE (root_path, repository) IN \
                 (SELECT v.root_path, v.repository FROM rotation_debt_volume v \
                  WHERE NOT (v.root_path=?1 AND v.repository=?2) \
                  AND NOT EXISTS (SELECT 1 FROM rotation_debt d \
                    WHERE d.root_path=v.root_path AND d.repository=v.repository) \
                  ORDER BY v.recorded_at_ms ASC LIMIT ?3)",
                params![root, repository, rows - MAX_DEBT_VOLUME_ROWS + 1],
            )
            .map_err(sqlite_error)?;
    }
    let rows: i64 = transaction
        .query_row(
            "SELECT count(*) FROM rotation_debt_volume \
             WHERE NOT (root_path=?1 AND repository=?2)",
            params![root, repository],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    if rows >= MAX_DEBT_VOLUME_ROWS {
        crate::phase_telemetry::add(
            "preparation_rotation_debt_volume_binding_cap_reached",
            Duration::ZERO,
        );
        // The caller rolls back, evictions included.
        return Ok((false, 0));
    }
    transaction
        .execute(
            "INSERT OR REPLACE INTO rotation_debt_volume(root_path, repository, payload_sha256, \
             root_identity, volume_uuid, rule, recorded_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                root,
                repository,
                payload_sha256,
                root_identity,
                volume_uuid.to_vec(),
                rule,
                now_ms()
            ],
        )
        .map_err(sqlite_error)?;
    Ok((true, evicted))
}
