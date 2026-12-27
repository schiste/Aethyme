//! Forgetting what a reader has cached.

use super::*;

/// Remove every cached answer computed for the reader class `visibility`,
/// returning how many. Call it when that class loses access: a new epoch
/// already stops them being served, and this also stops them being kept.
pub fn forget_reader(
    store: &mut CollaborationStore,
    visibility: &str,
) -> Result<usize, ContextError> {
    forget_reader_at(store, visibility, crate::clock::epoch_ms())
}

pub(super) fn forget_reader_at(
    store: &mut CollaborationStore,
    visibility: &str,
    now: i64,
) -> Result<usize, ContextError> {
    ensure_revocation_triggers(store.read_connection())?;
    let transaction = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let removed = transaction.execute(
        "DELETE FROM context_cache WHERE visibility = ?1",
        [visibility],
    )?;
    // An answer computed before this moment and stored after it must not
    // bring the class's rows back: storing checks this marker.
    transaction.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        (revocation_key(visibility), now.to_string()),
    )?;
    drop_orphan_members(&transaction)?;
    transaction.commit()?;
    Ok(removed)
}

pub(super) fn drop_orphan_members(connection: &rusqlite::Connection) -> rusqlite::Result<()> {
    connection.execute(
        "DELETE FROM context_cache_members
         WHERE cache_key NOT IN (SELECT cache_key FROM context_cache)",
        [],
    )?;
    Ok(())
}
