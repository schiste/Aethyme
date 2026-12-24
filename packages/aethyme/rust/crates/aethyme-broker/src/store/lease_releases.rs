//! Release leases inside a transaction.

use super::*;

/// Record one `lease.released` event per unreleased lease for `session_id`
/// (optionally scoped by path and kind), naming its generation and reason.
/// Expired rows carry their effective expiry time when included; request
/// acknowledgements exclude them because they no longer block the requested
/// path.
pub(super) fn record_lease_releases_in_tx(
    tx: &rusqlite::Transaction<'_>,
    session_id: i64,
    path: Option<&str>,
    kind: Option<&str>,
    now: i64,
    reason: &str,
    include_expired: bool,
) -> Result<Vec<i64>, BrokerError> {
    let held: Vec<(i64, String, i64, Option<i64>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, path, created_at, expires_at FROM leases
             WHERE session_id = ?1 AND released_at IS NULL
               AND (?2 IS NULL OR path = ?2)
               AND (?3 IS NULL OR kind = ?3)
               AND (?4 != 0 OR expires_at IS NULL OR expires_at > ?5)
             ORDER BY id",
        )?;
        stmt.query_map(
            params![session_id, path, kind, include_expired, now],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?
        .collect::<Result<_, _>>()?
    };
    let mut ids = Vec::with_capacity(held.len());
    for (lease_id, path, created_at, expires_at) in held {
        let (released_at, release_reason) = match expires_at {
            Some(expires_at) if expires_at <= now => (expires_at, "lease_expired"),
            _ => (now, reason),
        };
        insert_event(
            tx,
            released_at,
            crate::events::LEASE_RELEASED,
            Some(session_id),
            Some(&crate::events::lease_released_payload(
                &path,
                release_reason,
                lease_id,
                created_at,
            )),
        )?;
        ids.push(lease_id);
    }
    Ok(ids)
}

/// Release every lease `session_id` still holds, inside a terminal
/// transition's transaction: audited by [`record_lease_releases_in_tx`],
/// then the rows go. Scoped to this session, so a newer generation of the
/// same path held by another session is untouched.
pub(super) fn release_session_leases_in_tx(
    tx: &rusqlite::Transaction<'_>,
    session_id: i64,
    now: i64,
    reason: &str,
) -> Result<(), BrokerError> {
    record_lease_releases_in_tx(tx, session_id, None, None, now, reason, true)?;
    tx.execute("DELETE FROM leases WHERE session_id = ?1", [session_id])?;
    Ok(())
}
