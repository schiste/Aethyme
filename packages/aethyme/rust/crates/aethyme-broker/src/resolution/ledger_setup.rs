//! Creating and settling ledger rows.

use super::*;

/// Initialize the shared resolution-attempt ledger inside a caller-owned
/// transaction. Managed Local admission uses this with its reservation and
/// immutable binding writes so all authority commits atomically.
pub(crate) fn initialize_ledger_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
) -> Result<(), ResolutionError> {
    transaction.execute_batch(LEDGER)?;
    Ok(())
}

pub(super) fn settle(
    store: &mut CollaborationStore,
    row: i64,
    outcome: &str,
) -> Result<(), ResolutionError> {
    store.connection().execute(
        "UPDATE resolution_attempts SET outcome = ?2, async_state='settled'
         WHERE attempt_id = ?1",
        rusqlite::params![row, outcome],
    )?;
    Ok(())
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
