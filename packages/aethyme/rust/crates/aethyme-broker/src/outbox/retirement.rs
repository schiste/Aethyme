//! Retiring deliveries nobody is waiting for any more.

use super::*;
use rusqlite::{Connection, params};

/// Recorded on a delivery retired because its watch's session closed.
pub(crate) const OWNER_SESSION_CLOSED: &str = "owner_session_closed";

/// Fail every undelivered row whose watch belongs to a closed session.
///
/// Polling pauses such a watch, but rows queued before the session closed
/// stayed claimable for ever and would reach whoever holds the target by then.
/// A live claim is left to its worker; it is retired once it expires. Watches
/// paused by a person keep their rows. Runs in the caller's transaction.
pub(crate) fn retire_closed_session_deliveries(
    conn: &Connection,
    table: OutboxTable,
    now: i64,
) -> Result<usize, crate::BrokerError> {
    let (subscriptions, watches) = match table {
        OutboxTable::PullRequest => ("delivery_subscriptions", "pull_request_watches"),
        OutboxTable::Repository => ("repository_delivery_subscriptions", "repository_watches"),
    };
    let retired = conn.execute(
        &format!(
            "UPDATE {}
             SET status = 'failed', claimed_by = NULL, claim_expires_at = NULL,
                 last_error_code = ?2, updated_at = ?1
             WHERE (status = 'pending' OR (status = 'claimed' AND claim_expires_at <= ?1))
               AND subscription_id IN (
                   SELECT s.id FROM {subscriptions} s
                   JOIN {watches} w ON w.id = s.watch_id
                   JOIN sessions owner ON owner.id = w.session_id
                   WHERE owner.status IN ('closed', 'cleaned'))",
            table.sql_name()
        ),
        params![now, OWNER_SESSION_CLOSED],
    )?;
    if retired > 0 {
        let payload = serde_json::json!({
            "outbox": table.sql_name(),
            "count": retired,
            "error_code": OWNER_SESSION_CLOSED,
        });
        crate::store::insert_event(
            conn,
            now,
            "delivery.retired",
            None,
            Some(&payload.to_string()),
        )?;
    }
    Ok(retired)
}
