//! Beginning, advancing and acknowledging a lap.

use super::*;

/// Advance the durable keyset cursor before the caller acquires any
/// per-repository lease. The SQLite transaction is closed before filesystem
/// recovery, so publisher lock order remains repository lease -> journal.
///
/// Call after a bounded cache-root inventory attempt. Exact journal rows may
/// be processed even when unrelated inventory is incomplete; callers must then
/// mark the lap incomplete and cannot acknowledge it. An active lap resumes its
/// persisted cursor and generation unchanged; an idle or exhausted lap starts
/// at the current generation. Starting a lap never moves `completed_generation`,
/// so pending work remains visible until acknowledged.
pub(crate) fn begin_lap(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
) -> io::Result<u64> {
    validate_root(cache_root, root_identity)?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let root = cache_root.as_os_str().as_bytes();
    let generation = ensure_root(&transaction, root, root_identity)?;
    let lap_state: i64 = transaction
        .query_row(
            "SELECT lap_state FROM rotation_root WHERE root_path=?1",
            params![root],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    validate_lap_state(lap_state)?;
    if lap_state != LAP_ACTIVE {
        transaction
            .execute(
                "UPDATE rotation_root SET lap_generation=?2, cursor=NULL, \
                    lap_incomplete=0, lap_state=?3 WHERE root_path=?1",
                params![root, generation as i64, LAP_ACTIVE],
            )
            .map_err(sqlite_error)?;
    }
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)?;
    Ok(generation)
}

pub(crate) fn next_page(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
) -> io::Result<JournalPage> {
    next_page_inner(resource_db, cache_root, root_identity, MAX_PAGE_ROWS)
}

/// Acknowledge a complete keyset lap only after the caller's full cache-root
/// inventory and all debt work succeeded. Rechecking the generation, end-of-
/// lap state and empty debt set under one transaction prevents an external
/// publication or unresolved row from being reported as complete.
pub(crate) fn acknowledge_lap(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
    expected_generation: u64,
) -> io::Result<()> {
    validate_root(cache_root, root_identity)?;
    let expected_generation = i64::try_from(expected_generation)
        .map_err(|_| invalid_input("rotation generation is out of range"))?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let root = cache_root.as_os_str().as_bytes();
    ensure_root(&transaction, root, root_identity)?;
    let (generation, completed, lap_generation, cursor, incomplete, lap_state): (
        i64,
        i64,
        i64,
        Option<Vec<u8>>,
        i64,
        i64,
    ) = transaction
        .query_row(
            "SELECT generation, completed_generation, lap_generation, cursor, \
                lap_incomplete, lap_state FROM rotation_root WHERE root_path=?1",
            params![root],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .map_err(sqlite_error)?;
    validate_lap_state(lap_state)?;
    validate_rotation_state(
        generation,
        completed,
        lap_generation,
        cursor.as_deref(),
        incomplete,
        lap_state,
    )?;
    let debt_count: i64 = transaction
        .query_row(
            "SELECT count(*) FROM rotation_debt WHERE root_path=?1",
            params![root],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    if generation != expected_generation
        || lap_generation != generation
        || incomplete != 0
        || lap_state != LAP_EXHAUSTED
        || cursor.is_some()
        || debt_count != 0
        || completed > generation
    {
        return Err(invalid_data(
            "rotation journal lap is not eligible for completion",
        ));
    }
    transaction
        .execute(
            "UPDATE rotation_root SET completed_generation=?2, lap_state=?3 \
             WHERE root_path=?1",
            params![root, generation, LAP_IDLE],
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)
}

/// Keep a lap incomplete when filesystem or lease state could not be
/// classified. Rows themselves also remain pending; this bit covers failures
/// discovered outside a specific journal row, such as an incomplete bounded
/// cache-root inventory.
pub(crate) fn mark_lap_incomplete(
    resource_db: &Path,
    cache_root: &Path,
    root_identity: &[u8],
) -> io::Result<()> {
    validate_root(cache_root, root_identity)?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let root = cache_root.as_os_str().as_bytes();
    ensure_root(&transaction, root, root_identity)?;
    transaction
        .execute(
            "UPDATE rotation_root SET lap_incomplete=1 WHERE root_path=?1",
            params![root],
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)
}
