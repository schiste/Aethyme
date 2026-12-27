//! Loading debt records.

use super::*;

/// Read one exact row while checking that the journal's remembered cache-root
/// identity still matches this invocation. A replaced or unavailable root is
/// an error and cannot be used to reconstruct an in-cache witness.
pub(crate) fn load(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
) -> io::Result<Option<Vec<u8>>> {
    Ok(
        load_record(resource_db, cache_root, root_identity, repository)?
            .map(|record| record.payload),
    )
}

/// Read one exact row and its durable replacement identity. Schema-v2 rows
/// remain readable as protocol 2 with no replacement identity; callers must
/// apply the narrower legacy recovery rules before adopting them.
pub(crate) fn load_record(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    repository: &str,
) -> io::Result<Option<LoadedDebt>> {
    validate_root(cache_root, root_identity)?;
    validate_repository(repository)?;
    let path = path_for_resource_db(resource_db)?;
    let Some(mut connection) = open_reader(&path)? else {
        return Ok(None);
    };
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(sqlite_error)?;
    if !ensure_schema(&transaction, false)? {
        return Err(invalid_data("rotation debt journal schema is absent"));
    }
    let root = cache_root.as_os_str().as_bytes();
    let version: i64 = transaction
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    let state: Option<RotationRootRow> = transaction
        .query_row(
            "SELECT root_identity, generation, completed_generation, lap_generation, cursor, \
                lap_incomplete, lap_state \
             FROM rotation_root WHERE root_path=?1",
            params![root],
            |row| {
                Ok(RotationRootRow {
                    root_identity: row.get(0)?,
                    generation: row.get(1)?,
                    completed_generation: row.get(2)?,
                    lap_generation: row.get(3)?,
                    cursor: row.get(4)?,
                    lap_incomplete: row.get(5)?,
                    lap_state: row.get(6)?,
                })
            },
        )
        .optional()
        .map_err(sqlite_error)?;
    let debt_count: i64 = transaction
        .query_row(
            "SELECT count(*) FROM rotation_debt WHERE root_path=?1",
            params![root],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    if debt_count > MAX_DEBT_ROWS {
        return Err(invalid_data("rotation journal state is malformed"));
    }
    let row = match version {
        2 => transaction
            .query_row(
                "SELECT length(payload), \
                 CASE WHEN length(payload) BETWEEN 1 AND ?1 THEN payload ELSE NULL END \
                 FROM rotation_debt WHERE root_path=?2 AND repository=?3",
                params![MAX_RECORD_BYTES as i64, root, repository],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<Vec<u8>>>(1)?,
                        2_i64,
                        None,
                        None,
                    ))
                },
            )
            .optional()
            .map_err(sqlite_error)?,
        SCHEMA_VERSION => transaction
            .query_row(
                "SELECT length(payload), \
                 CASE WHEN length(payload) BETWEEN 1 AND ?1 THEN payload ELSE NULL END, \
                 protocol_version, length(fresh_store_identity), \
                 CASE WHEN fresh_store_identity IS NULL OR \
                 length(fresh_store_identity) BETWEEN 1 AND ?4 \
                 THEN fresh_store_identity ELSE NULL END \
                 FROM rotation_debt WHERE root_path=?2 AND repository=?3",
                params![
                    MAX_RECORD_BYTES as i64,
                    root,
                    repository,
                    MAX_ROOT_IDENTITY_BYTES as i64,
                ],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<Vec<u8>>>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<Vec<u8>>>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(sqlite_error)?,
        _ => return Err(invalid_data("rotation debt journal schema is unsupported")),
    };
    let loaded = match row {
        None => None,
        Some((length, payload, protocol_version, identity_length, identity)) => {
            if !(1..=MAX_RECORD_BYTES as i64).contains(&length)
                || !matches!(protocol_version, 2 | 3)
            {
                return Err(invalid_data("rotation debt row exceeds its size limit"));
            }
            let payload =
                payload.ok_or_else(|| invalid_data("rotation debt payload is unavailable"))?;
            let fresh_store_identity = match (identity_length, identity) {
                (None, None) => None,
                (Some(length), Some(identity))
                    if (1..=MAX_ROOT_IDENTITY_BYTES as i64).contains(&length) =>
                {
                    Some(identity)
                }
                _ => {
                    return Err(invalid_data(
                        "rotation debt identity exceeds its size limit",
                    ));
                }
            };
            Some(LoadedDebt {
                payload,
                protocol_version: protocol_version as u8,
                fresh_store_identity,
            })
        }
    };
    let Some(state) = state else {
        if debt_count != 0 {
            return Err(invalid_data(
                "rotation debt rows exist without a root journal record",
            ));
        }
        transaction.commit().map_err(sqlite_error)?;
        return Ok(None);
    };
    validate_root_row(&state)?;
    if state.root_identity != root_identity {
        if root_state_is_clean(&state, debt_count) {
            transaction.commit().map_err(sqlite_error)?;
            return Ok(None);
        }
        return Err(invalid_data(
            "preparation cache root identity differs from its durable journal",
        ));
    }
    transaction.commit().map_err(sqlite_error)?;
    Ok(loaded)
}
