//! Whether a root has debt rows.

use super::*;

/// Return true if the exact override-root path or any component-bounded child
/// has journal history. The query is literal byte-prefix matching, not SQL
/// LIKE, so wildcard bytes and sibling path prefixes cannot broaden it.
pub(crate) fn has_rows_at_or_below_root(resource_db: &Path, cache_root: &Path) -> io::Result<bool> {
    let root = root_path_bytes(cache_root)?;
    let mut prefix = Vec::with_capacity(root.len() + 1);
    prefix.extend_from_slice(root);
    prefix.push(b'/');

    let path = path_for_resource_db(resource_db)?;
    let Some(connection) = open_reader(&path)? else {
        return Ok(false);
    };
    if !ensure_schema(&connection, false)? {
        return Err(invalid_data("rotation journal schema is unsupported"));
    }
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    if version != 2 && version != SCHEMA_VERSION {
        return Err(invalid_data("rotation journal schema is unsupported"));
    }

    // A normal root row is the usual case, but a malformed database can hold
    // orphan debt rows with foreign-key checks disabled. Check both tables so
    // orphaned history also blocks initialization of a reused path. The table
    // names are static and every scan is capped before the caller trusts a
    // negative result.
    for (table, row_cap) in [
        ("rotation_root", MAX_ROOT_ROWS),
        ("rotation_debt", MAX_DEBT_ROWS),
    ] {
        let sql = format!(
            "SELECT length(root_path), \
             CASE WHEN length(root_path) BETWEEN 1 AND ?1 THEN root_path ELSE NULL END \
             FROM {table} LIMIT ?2"
        );
        let mut statement = connection.prepare(&sql).map_err(sqlite_error)?;
        let mut rows = statement
            .query(params![MAX_ROOT_BYTES as i64, row_cap + 1])
            .map_err(sqlite_error)?;
        let mut count = 0_i64;
        while let Some(row) = rows.next().map_err(sqlite_error)? {
            count += 1;
            if count > row_cap {
                return Err(invalid_data(
                    "rotation journal root-path row cap is exceeded",
                ));
            }
            let length: i64 = row.get(0).map_err(sqlite_error)?;
            if !(1..=MAX_ROOT_BYTES as i64).contains(&length) {
                return Err(invalid_data(
                    "rotation journal root path exceeds its size bound",
                ));
            }
            let recorded: Vec<u8> = row
                .get::<_, Option<Vec<u8>>>(1)
                .map_err(sqlite_error)?
                .ok_or_else(|| invalid_data("rotation journal root path is unavailable"))?;
            if recorded.as_slice() == root || recorded.starts_with(&prefix) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Detect orphan debt rows using the root-path prefix of the composite
/// primary key. Missing root metadata is no debt only when this indexed
/// lookup also proves that no child rows remain.
pub(super) fn root_has_debt_rows(connection: &Connection, root: &[u8]) -> io::Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM rotation_debt WHERE root_path=?1)",
            params![root],
            |row| row.get(0),
        )
        .map_err(sqlite_error)
}

pub(super) fn root_state_is_clean(state: &RotationRootRow, debt_count: i64) -> bool {
    debt_count == 0
        && state.generation == state.completed_generation
        && state.lap_generation == state.generation
        && state.cursor.is_none()
        && state.lap_incomplete == 0
        && state.lap_state == LAP_IDLE
}
