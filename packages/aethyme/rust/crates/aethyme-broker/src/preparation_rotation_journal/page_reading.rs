//! Reading one page of a lap.

use super::*;

pub(super) fn next_page_inner(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    page_rows: i64,
) -> io::Result<JournalPage> {
    if !(1..=MAX_PAGE_ROWS).contains(&page_rows) {
        return Err(invalid_input("rotation journal page size is invalid"));
    }
    validate_root(cache_root, root_identity)?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let root = cache_root.as_os_str().as_bytes();
    let generation = ensure_root(&transaction, root, root_identity)?;
    let (lap_generation, cursor, lap_state): (i64, Option<Vec<u8>>, i64) = transaction
        .query_row(
            "SELECT lap_generation, cursor, lap_state \
             FROM rotation_root WHERE root_path=?1",
            params![root],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(sqlite_error)?;
    validate_lap_state(lap_state)?;
    if lap_state != LAP_ACTIVE {
        return Err(invalid_data(
            "rotation journal lap must be started before reading pages",
        ));
    }
    if generation as i64 != lap_generation && cursor.is_none() {
        transaction
            .execute(
                "UPDATE rotation_root SET lap_generation=?2 \
                 WHERE root_path=?1",
                params![root, generation as i64],
            )
            .map_err(sqlite_error)?;
    } else if generation as i64 != lap_generation {
        // Keep the in-flight keyset cursor so repeated low-key publications
        // cannot restart the same prefix forever. This lap cannot complete
        // because it did not observe a stable generation.
        transaction
            .execute(
                "UPDATE rotation_root SET lap_incomplete=1 WHERE root_path=?1",
                params![root],
            )
            .map_err(sqlite_error)?;
    }

    let mut entries = Vec::new();
    {
        let mut statement = transaction
            .prepare(
                "SELECT CAST(repository AS BLOB), length(payload), \
                 length(fresh_store_identity), \
                 CASE WHEN fresh_store_identity IS NULL OR \
                 length(fresh_store_identity) BETWEEN 1 AND 512 \
                 THEN fresh_store_identity ELSE NULL END \
                 FROM rotation_debt \
                 WHERE root_path=?1 AND (?2 IS NULL OR CAST(repository AS BLOB)>?2) \
                 ORDER BY CAST(repository AS BLOB) LIMIT ?3",
            )
            .map_err(sqlite_error)?;
        let rows = statement
            .query_map(params![root, cursor, page_rows], |row| {
                let sort_key: Vec<u8> = row.get(0)?;
                let payload_length: i64 = row.get(1)?;
                let identity_length: Option<i64> = row.get(2)?;
                let identity: Option<Vec<u8>> = row.get(3)?;
                let identity_valid = match (identity_length, identity.as_ref()) {
                    (None, None) => true,
                    (Some(length), Some(_)) => {
                        (1..=MAX_ROOT_IDENTITY_BYTES as i64).contains(&length)
                    }
                    _ => false,
                };
                let repository = std::str::from_utf8(&sort_key)
                    .ok()
                    .filter(|value| valid_repository(value))
                    .map(str::to_owned);
                Ok(JournalDebt {
                    repository,
                    sort_key,
                    payload_valid: (1..=MAX_RECORD_BYTES as i64).contains(&payload_length)
                        && identity_valid,
                    fresh_store_identity: identity.filter(|_| identity_valid),
                })
            })
            .map_err(sqlite_error)?;
        for row in rows {
            let row = row.map_err(sqlite_error)?;
            if row.sort_key.len() > MAX_DATABASE_BYTES as usize {
                return Err(invalid_data("rotation debt key exceeds the database bound"));
            }
            entries.push(row);
        }
    }
    if let Some(last) = entries.last() {
        transaction
            .execute(
                "UPDATE rotation_root SET cursor=?2 WHERE root_path=?1",
                params![root, last.sort_key],
            )
            .map_err(sqlite_error)?;
        transaction.commit().map_err(sqlite_error)?;
        check_database_size(&path)?;
        return Ok(JournalPage {
            generation,
            entries,
            lap_exhausted: false,
        });
    }

    transaction
        .execute(
            "UPDATE rotation_root SET cursor=NULL, lap_state=?2 WHERE root_path=?1",
            params![root, LAP_EXHAUSTED],
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)?;
    Ok(JournalPage {
        generation,
        entries,
        lap_exhausted: true,
    })
}
