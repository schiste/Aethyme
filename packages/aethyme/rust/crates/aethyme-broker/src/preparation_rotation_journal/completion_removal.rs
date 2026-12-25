//! Removing a completed debt row.

use super::*;

pub(crate) fn complete_verified(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    expected_payload: &[u8],
    expected_fresh_store_identity: &[u8],
) -> io::Result<()> {
    validate_inputs(cache_root, root_identity, repository, expected_payload)?;
    if expected_fresh_store_identity.is_empty()
        || expected_fresh_store_identity.len() > MAX_ROOT_IDENTITY_BYTES
    {
        return Err(invalid_input(
            "fresh preparation-cache identity is malformed",
        ));
    }
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let root = cache_root.as_os_str().as_bytes();
    ensure_root(&transaction, root, root_identity)?;
    let current: Option<(i64, Option<i64>, Option<Vec<u8>>)> = transaction
        .query_row(
            "SELECT payload=?3, length(fresh_store_identity), \
             CASE WHEN fresh_store_identity IS NULL OR \
             length(fresh_store_identity) BETWEEN 1 AND 512 \
             THEN fresh_store_identity ELSE NULL END \
             FROM rotation_debt WHERE root_path=?1 AND repository=?2",
            params![root, repository, expected_payload],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(sqlite_error)?;
    match current {
        Some((1, Some(length), Some(current_identity)))
            if (1..=MAX_ROOT_IDENTITY_BYTES as i64).contains(&length)
                && current_identity == expected_fresh_store_identity =>
        {
            let deleted = transaction
                .execute(
                    "DELETE FROM rotation_debt WHERE root_path=?1 AND repository=?2 \
                     AND payload=?3 AND fresh_store_identity=?4",
                    params![
                        root,
                        repository,
                        expected_payload,
                        expected_fresh_store_identity
                    ],
                )
                .map_err(sqlite_error)?;
            if deleted != 1 {
                return Err(invalid_data("rotation debt changed during completion"));
            }
            // The root's last debt row may be gone: its keys may no longer
            // need protection.
            prune_unprotected_volume_keys(&transaction, root, None)?;
        }
        None => {}
        Some(_) => return Err(invalid_data("rotation debt row changed before completion")),
    }
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)
}
