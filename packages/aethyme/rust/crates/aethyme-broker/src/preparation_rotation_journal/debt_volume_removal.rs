//! Removing debt volume bindings and unprotected keys.

use super::*;

/// Remove `repository`'s debt binding once the debt with `payload` is fully
/// recovered: no record of it remains to re-prove. A binding of another
/// payload (a later debt) is kept.
pub(crate) fn forget_debt_volume(
    resource_db: &Path,
    cache_root: &Path,
    repository: &str,
    payload: &[u8],
) -> io::Result<()> {
    let root = root_path_bytes(cache_root)?;
    validate_repository(repository)?;
    let path = path_for_resource_db(resource_db)?;
    if open_reader(&path)?.is_none() {
        return Ok(());
    }
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    if !table_exists(&connection, "rotation_debt_volume")? {
        return Ok(());
    }
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    transaction
        .execute(
            "DELETE FROM rotation_debt_volume \
             WHERE root_path=?1 AND repository=?2 AND payload_sha256=?3",
            params![root, repository, Sha256::digest(payload).to_vec()],
        )
        .map_err(sqlite_error)?;
    // With the binding gone its volume's keys may no longer be protected.
    prune_unprotected_volume_keys(&transaction, root, None)?;
    transaction.commit().map_err(sqlite_error)?;
    Ok(())
}

/// Trim `root`'s `rotation_volume_key` rows to the newest
/// [`MAX_VOLUME_KEYS_PER_ROOT`] per volume UUID, for every UUID no pending
/// debt can still need: nothing while the root has a `rotation_debt` row,
/// and never a UUID that a `rotation_debt_volume` binding of the root names
/// (its stage proofs can outlive the debt row). Runs when protection can
/// lift (a debt row completes, a binding is forgotten) and before a new key
/// is checked against the cap, so unprotected keys never cause a refusal.
/// `keep` (the key just recorded) always counts among the newest.
pub(super) fn prune_unprotected_volume_keys(
    connection: &Connection,
    root: &[u8],
    keep: Option<&str>,
) -> io::Result<()> {
    if !table_exists(connection, "rotation_volume_key")? {
        return Ok(());
    }
    let binding_guard = if table_exists(connection, "rotation_debt_volume")? {
        "AND NOT EXISTS (SELECT 1 FROM rotation_debt_volume d \
           WHERE d.root_path=?1 AND d.volume_uuid=rotation_volume_key.volume_uuid)"
    } else {
        ""
    };
    connection
        .execute(
            &format!(
                "DELETE FROM rotation_volume_key WHERE root_path=?1 \
                 AND NOT EXISTS (SELECT 1 FROM rotation_debt WHERE root_path=?1) \
                 {binding_guard} \
                 AND filesystem_key NOT IN (SELECT i.filesystem_key FROM rotation_volume_key i \
                   WHERE i.root_path=?1 AND i.volume_uuid=rotation_volume_key.volume_uuid \
                   ORDER BY i.filesystem_key=?3 DESC, i.recorded_at_ms DESC, \
                     i.filesystem_key DESC LIMIT ?2)"
            ),
            // An empty key never matches: recorded keys are 3 to 160 bytes.
            params![root, MAX_VOLUME_KEYS_PER_ROOT, keep.unwrap_or("")],
        )
        .map_err(sqlite_error)?;
    Ok(())
}
