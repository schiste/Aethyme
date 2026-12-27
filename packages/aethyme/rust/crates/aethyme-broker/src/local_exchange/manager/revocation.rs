//! Disabling and revoking a peer.

use super::*;

pub(super) fn clear_projection(
    conn: &rusqlite::Connection,
    id: &RecordId,
) -> Result<(), ExchangeError> {
    conn.execute(
        "DELETE FROM local_exchange_projection WHERE binding=?1",
        [id.as_str()],
    )?;
    conn.execute(
        "UPDATE local_exchange_events SET applied=2 WHERE binding=?1 AND applied=0",
        [id.as_str()],
    )?;
    conn.execute(
        "UPDATE local_exchange_streams SET valid=0 WHERE binding=?1",
        [id.as_str()],
    )?;
    Ok(())
}

pub(super) fn revoke(store: &mut CollaborationStore, id: &RecordId) -> Result<(), ExchangeError> {
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    clear_projection(&tx, id)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn is_revocation(e: &ExchangeError) -> bool {
    matches!(
        e,
        ExchangeError::Forbidden | ExchangeError::Stale | ExchangeError::Expired
    )
}

/// Disable is operator action under the Local epoch; retained history and
/// independently retained source remain intact, remote current views are gone.
pub fn disable(
    store: &mut CollaborationStore,
    peer: &AppointedPeer<'_>,
) -> Result<(), ExchangeError> {
    let _guard = authority::guard(store, &peer.epoch)?;
    let tx = store
        .connection()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "UPDATE local_exchange_bindings SET enabled=0 WHERE id=?1",
        [peer.id.as_str()],
    )?;
    clear_projection(&tx, &peer.id)?;
    tx.commit()?;
    Ok(())
}
