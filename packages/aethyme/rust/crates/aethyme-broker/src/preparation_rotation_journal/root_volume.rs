//! The volume a cache root is bound to.

use super::*;

/// Stable volume bindings for root rows. Additive at schema version 3: older
/// binaries check only that `rotation_root` and `rotation_debt` exist, so they
/// keep working and ignore this table. A row binds a volume UUID to the exact
/// `root_identity` bytes it was recorded with; once the root row's identity
/// changes (for example an older binary reset a clean root), the binding no
/// longer applies and is ignored.
const ROOT_VOLUME_TABLE: &str = "CREATE TABLE IF NOT EXISTS rotation_root_volume(
    root_path BLOB PRIMARY KEY NOT NULL CHECK(length(root_path) BETWEEN 1 AND 4096),
    root_identity BLOB NOT NULL CHECK(length(root_identity) BETWEEN 1 AND 512),
    volume_uuid BLOB NOT NULL CHECK(length(volume_uuid)=16),
    rule TEXT NOT NULL CHECK(length(rule) BETWEEN 1 AND 64),
    recorded_at_ms INTEGER NOT NULL
 ) WITHOUT ROWID;";

/// Rule recorded when a root's volume UUID is first observed while the saved
/// identity still matches the live root exactly.
pub(crate) const ROOT_VOLUME_OBSERVED: &str = "observed";

/// One root row's identity state, read without mutating the journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RootVolumeState {
    pub(crate) saved_identity: Vec<u8>,
    /// No debt rows and every lap counter settled: `ensure_root` may reset it.
    pub(crate) clean: bool,
    pub(crate) debt_rows: i64,
    /// Volume UUID bound to exactly `saved_identity`, when one was recorded.
    pub(crate) bound_volume: Option<[u8; 16]>,
}

/// Read a root row's saved identity, settlement and volume binding. `None`
/// when the journal or the row does not exist.
pub(crate) fn root_volume_state(
    resource_db: &Path,
    cache_root: &Path,
) -> io::Result<Option<RootVolumeState>> {
    let root = root_path_bytes(cache_root)?;
    let path = path_for_resource_db(resource_db)?;
    let Some(mut connection) = open_reader(&path)? else {
        return Ok(None);
    };
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(sqlite_error)?;
    if !ensure_schema(&transaction, false)? {
        return Ok(None);
    }
    let state: Option<RotationRootRow> = transaction
        .query_row(
            "SELECT root_identity, generation, completed_generation, lap_generation, cursor, \
             lap_incomplete, lap_state FROM rotation_root WHERE root_path=?1",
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
    let Some(state) = state else {
        return Ok(None);
    };
    validate_root_row(&state)?;
    let debt_rows: i64 = transaction
        .query_row(
            "SELECT count(*) FROM rotation_debt WHERE root_path=?1",
            params![root],
            |row| row.get(0),
        )
        .map_err(sqlite_error)?;
    let bound_volume = read_bound_volume(&transaction, root, &state.root_identity)?;
    Ok(Some(RootVolumeState {
        clean: root_state_is_clean(&state, debt_rows),
        saved_identity: state.root_identity,
        debt_rows,
        bound_volume,
    }))
}

fn read_bound_volume(
    connection: &Connection,
    root: &[u8],
    identity: &[u8],
) -> io::Result<Option<[u8; 16]>> {
    let exists = connection
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name='rotation_root_volume'",
            [],
            |_| Ok(true),
        )
        .optional()
        .map_err(sqlite_error)?
        .unwrap_or(false);
    if !exists {
        return Ok(None);
    }
    let uuid: Option<Vec<u8>> = connection
        .query_row(
            "SELECT volume_uuid FROM rotation_root_volume WHERE root_path=?1 AND root_identity=?2",
            params![root, identity],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_error)?;
    Ok(uuid
        .and_then(|bytes| <[u8; 16]>::try_from(bytes.as_slice()).ok())
        .filter(|uuid| uuid.iter().any(|byte| *byte != 0)))
}

/// Bind `volume_uuid` to the root row under `rule`. When `expected_saved`
/// differs from `live_identity`, first rewrite the row's identity to the live
/// one, keeping its generations, cursor and lap state, but only while the row
/// still holds `expected_saved` and the root has no debt rows (their payloads
/// name the old identity). Returns false, changing nothing, when the row moved
/// on in the meantime. The caller proves the same-object rule first.
pub(crate) fn bind_root_volume(
    resource_db: &Path,
    cache_root: &Path,
    expected_saved: &[u8],
    live_identity: &[u8],
    volume_uuid: [u8; 16],
    rule: &str,
    recorded_at_ms: i64,
) -> io::Result<bool> {
    validate_root(cache_root, expected_saved)?;
    validate_root(cache_root, live_identity)?;
    if rule.is_empty() || rule.len() > 64 || volume_uuid.iter().all(|byte| *byte == 0) {
        return Err(invalid_input(
            "preparation cache root volume binding is invalid",
        ));
    }
    let root = root_path_bytes(cache_root)?;
    let path = path_for_resource_db(resource_db)?;
    let mut connection = open_writer(&path)?;
    ensure_writer_schema(&mut connection)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sqlite_error)?;
    let saved: Option<Vec<u8>> = transaction
        .query_row(
            "SELECT root_identity FROM rotation_root WHERE root_path=?1",
            params![root],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_error)?;
    if saved.as_deref() != Some(expected_saved) {
        return Ok(false);
    }
    if expected_saved != live_identity {
        if root_has_debt_rows(&transaction, root)? {
            return Ok(false);
        }
        let changed = transaction
            .execute(
                "UPDATE rotation_root SET root_identity=?2 WHERE root_path=?1 AND root_identity=?3",
                params![root, live_identity, expected_saved],
            )
            .map_err(sqlite_error)?;
        if changed != 1 {
            return Ok(false);
        }
    }
    transaction
        .execute_batch(ROOT_VOLUME_TABLE)
        .map_err(sqlite_error)?;
    transaction
        .execute(
            "DELETE FROM rotation_root_volume \
             WHERE root_path NOT IN (SELECT root_path FROM rotation_root)",
            [],
        )
        .map_err(sqlite_error)?;
    transaction
        .execute(
            "INSERT OR REPLACE INTO rotation_root_volume(root_path, root_identity, volume_uuid, \
             rule, recorded_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                root,
                live_identity,
                volume_uuid.to_vec(),
                rule,
                recorded_at_ms
            ],
        )
        .map_err(sqlite_error)?;
    transaction.commit().map_err(sqlite_error)?;
    check_database_size(&path)?;
    Ok(true)
}
