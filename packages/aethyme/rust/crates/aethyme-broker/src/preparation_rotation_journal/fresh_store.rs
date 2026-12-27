//! Recording the identity of a fresh store.

use super::*;

/// Bind the exact staged replacement identity to a published debt row.
/// `None` may transition to one identity once; an exact retry is harmless,
/// while a different identity is always refused. The caller must already
/// hold the repository lease and have verified the root-level stage proof.
pub(crate) fn record_fresh_store_identity(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
    expected_payload: &[u8],
    fresh_store_identity: &[u8],
) -> io::Result<()> {
    validate_inputs(cache_root, root_identity, repository, expected_payload)?;
    if fresh_store_identity.is_empty() || fresh_store_identity.len() > MAX_ROOT_IDENTITY_BYTES {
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
    let row: Option<(i64, Option<i64>, Option<Vec<u8>>)> = transaction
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
    match row {
        Some((1, Some(length), Some(current)))
            if (1..=MAX_ROOT_IDENTITY_BYTES as i64).contains(&length)
                && current == fresh_store_identity => {}
        Some((1, None, None)) => {
            let changed = transaction
                .execute(
                    "UPDATE rotation_debt SET fresh_store_identity=?3 \
                     WHERE root_path=?1 AND repository=?2 \
                     AND payload=?4 AND fresh_store_identity IS NULL",
                    params![root, repository, fresh_store_identity, expected_payload],
                )
                .map_err(sqlite_error)?;
            if changed != 1 {
                return Err(invalid_data(
                    "rotation debt changed before stage identity binding",
                ));
            }
        }
        Some((1, _, _)) => {
            return Err(invalid_data(
                "rotation debt or staged replacement identity changed",
            ));
        }
        Some(_) => {
            return Err(invalid_data(
                "rotation debt payload changed before stage identity binding",
            ));
        }
        None => {
            return Err(invalid_data(
                "rotation debt disappeared before stage binding",
            ));
        }
    }
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)
}
