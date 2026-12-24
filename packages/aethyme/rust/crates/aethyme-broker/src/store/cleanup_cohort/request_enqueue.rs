//! Queue a checkout cleanup request.

use super::*;

/// Insert the per-session outbox row in the same transaction as the closed
/// state transition. A repeated close preserves an existing pending request
/// and does not resurrect one that was already completed.
pub(crate) fn enqueue_checkout_cleanup_in_tx(
    tx: &rusqlite::Transaction<'_>,
    session_id: i64,
    closed_at_ms: i64,
    grace_hours: u32,
    compact_checkout: bool,
) -> Result<usize, BrokerError> {
    enqueue_checkout_cleanup_in_tx_at(
        tx,
        session_id,
        closed_at_ms,
        closed_at_ms,
        grace_hours,
        compact_checkout,
    )
}

pub(super) fn enqueue_checkout_cleanup_in_tx_at(
    tx: &rusqlite::Transaction<'_>,
    session_id: i64,
    closed_at_ms: i64,
    requested_at_ms: i64,
    grace_hours: u32,
    compact_checkout: bool,
) -> Result<usize, BrokerError> {
    let not_before_ms =
        closed_at_ms.saturating_add(i64::from(grace_hours).saturating_mul(3_600_000));
    Ok(tx.execute(
        "INSERT INTO closed_checkout_cleanup_requests (
             session_id, requested_at_ms, not_before_ms, completed_at_ms,
             last_progress_at_ms, compact_requested_at_ms,
             compact_retry_after_ms, compact_completed_at_ms
         ) SELECT ?1, ?2, ?3, NULL, ?2, ?4, NULL, NULL
           FROM sessions WHERE id = ?1 AND cleanup_state = 'closed'
         ON CONFLICT(session_id) DO UPDATE SET
             requested_at_ms = MIN(requested_at_ms, excluded.requested_at_ms),
             not_before_ms = MAX(
                 closed_checkout_cleanup_requests.not_before_ms,
                 excluded.not_before_ms
             ),
             last_progress_at_ms = MAX(last_progress_at_ms, excluded.last_progress_at_ms),
             compact_requested_at_ms = CASE
                 WHEN excluded.compact_requested_at_ms IS NOT NULL
                      AND closed_checkout_cleanup_requests.compact_completed_at_ms IS NULL
                 THEN COALESCE(
                     closed_checkout_cleanup_requests.compact_requested_at_ms,
                     excluded.compact_requested_at_ms
                 )
                 ELSE closed_checkout_cleanup_requests.compact_requested_at_ms
             END,
             compact_retry_after_ms = CASE
                 WHEN excluded.compact_requested_at_ms IS NOT NULL
                      AND closed_checkout_cleanup_requests.compact_completed_at_ms IS NULL
                 THEN NULL
                 ELSE closed_checkout_cleanup_requests.compact_retry_after_ms
             END
         WHERE closed_checkout_cleanup_requests.completed_at_ms IS NULL",
        params![
            session_id,
            requested_at_ms,
            not_before_ms,
            compact_checkout.then_some(requested_at_ms)
        ],
    )?)
}

pub(super) fn latest_session_finish_marked_kept(
    conn: &rusqlite::Connection,
    session_id: i64,
) -> Result<bool, BrokerError> {
    let payload = conn
        .query_row(
            "SELECT payload_json FROM events
             WHERE session_id = ?1 AND kind = ?2
             ORDER BY id DESC LIMIT 1",
            params![session_id, crate::events::SESSION_FINISHED],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(payload
        .as_deref()
        .and_then(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
        .and_then(|payload| {
            payload
                .pointer("/cleanup/kept")
                .and_then(serde_json::Value::as_bool)
        })
        .unwrap_or(false))
}
