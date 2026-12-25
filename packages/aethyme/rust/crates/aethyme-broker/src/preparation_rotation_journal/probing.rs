//! Probing the journal for debt.

use super::*;

/// Read the journal without creating or mutating it. `Ok(None)` means there
/// is no journal file yet; callers must still inspect bounded in-cache
/// witnesses for legacy or interrupted publication states.
pub(crate) fn probe(
    resource_db: &Path,
    cache_root: &Path,
    current_root_identity: Option<&[u8]>,
) -> io::Result<Option<JournalProbe>> {
    let root = root_path_bytes(cache_root)?;
    if let Some(identity) = current_root_identity {
        validate_root(cache_root, identity)?;
    }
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
    let probe = match state {
        None => {
            if debt_count > 0 {
                JournalProbe::Unknown
            } else {
                JournalProbe::NoDebt
            }
        }
        Some(state) => {
            validate_root_row(&state)?;
            let pending = !root_state_is_clean(&state, debt_count);
            if current_root_identity
                .is_some_and(|identity| identity != state.root_identity.as_slice())
            {
                if pending {
                    JournalProbe::Unknown
                } else {
                    JournalProbe::NoDebt
                }
            } else if current_root_identity.is_none() && pending {
                JournalProbe::Unknown
            } else if pending {
                JournalProbe::Pending
            } else {
                JournalProbe::NoDebt
            }
        }
    };
    transaction.commit().map_err(sqlite_error)?;
    Ok(Some(probe))
}
