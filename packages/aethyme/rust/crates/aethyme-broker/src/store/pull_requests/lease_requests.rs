//! Resolve lease release requests and prune events.

use super::*;

impl BrokerStore {
    /// Atomically release the holder's currently active overlapping leases
    /// and record an acknowledgement or stale-holder grant. Rechecking the
    /// request and requester inside the write transaction orders this against
    /// requester closure and competing outcomes.
    pub(crate) fn resolve_lease_release_request(
        &mut self,
        request_id: i64,
        holder_session_id: i64,
        outcome_kind: &str,
        outcome_reason: Option<&str>,
    ) -> Result<bool, BrokerError> {
        if !matches!(
            outcome_kind,
            crate::events::LEASE_RELEASE_ACKED | crate::events::LEASE_RELEASE_GRANTED
        ) {
            return Ok(false);
        }

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = tx
            .query_row(
                "SELECT ts, session_id, payload_json FROM events
                 WHERE id = ?1 AND kind = ?2",
                params![request_id, crate::events::LEASE_RELEASE_REQUESTED],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((requested_at, requester_event_session_id, Some(payload))) = request else {
            return Ok(false);
        };
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(&payload) else {
            return Ok(false);
        };
        let Some(path) = payload.get("path").and_then(serde_json::Value::as_str) else {
            return Ok(false);
        };
        let Some(requester_session_id) = payload
            .get("requester_session_id")
            .and_then(serde_json::Value::as_i64)
        else {
            return Ok(false);
        };
        let Some(requested_holder_id) = payload
            .get("holder_session_id")
            .and_then(serde_json::Value::as_i64)
        else {
            return Ok(false);
        };
        if requester_event_session_id != Some(requester_session_id)
            || requested_holder_id != holder_session_id
        {
            return Ok(false);
        }

        let has_outcome = {
            let mut stmt = tx.prepare(
                "SELECT payload_json FROM events
                 WHERE id > ?1 AND kind IN (?2, ?3, ?4)
                 ORDER BY id",
            )?;
            let rows = stmt.query_map(
                params![
                    request_id,
                    crate::events::LEASE_RELEASE_ACKED,
                    crate::events::LEASE_RELEASE_DECLINED,
                    crate::events::LEASE_RELEASE_GRANTED,
                ],
                |row| row.get::<_, Option<String>>(0),
            )?;
            let mut found = false;
            for row in rows {
                if row?
                    .and_then(|payload| serde_json::from_str::<serde_json::Value>(&payload).ok())
                    .and_then(|payload| payload.get("request_id").and_then(|id| id.as_i64()))
                    == Some(request_id)
                {
                    found = true;
                    break;
                }
            }
            found
        };
        if has_outcome {
            return Ok(false);
        }

        let requester_state = tx
            .query_row(
                "SELECT status, closed_at, updated_at FROM sessions WHERE id = ?1",
                [requester_session_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((status, closed_at, updated_at)) = requester_state else {
            return Ok(false);
        };
        if matches!(status.as_str(), "closed" | "cleaned")
            && closed_at.unwrap_or(updated_at) >= requested_at
        {
            return Ok(false);
        }
        // Current status alone is insufficient: a closed requester may have
        // been reused before this transaction. Its closure after the request
        // still cancels that request, even if reuse made the session active.
        let requester_closed_after_request: bool = tx.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM events
                 WHERE session_id = ?1 AND id > ?2
                   AND kind IN (?3, ?4, ?5, ?6)
             )",
            params![
                requester_session_id,
                request_id,
                "session.closed",
                "session.cleaned",
                "session.abandoned",
                crate::events::SESSION_FINISHED,
            ],
            |row| row.get(0),
        )?;
        if requester_closed_after_request {
            return Ok(false);
        }

        let now = now_ms();
        let active_paths = {
            let mut stmt = tx.prepare(
                "SELECT l.path FROM leases l
                 JOIN sessions s ON s.id = l.session_id
                 WHERE l.session_id = ?1 AND l.released_at IS NULL
                   AND (l.expires_at IS NULL OR l.expires_at > ?2)
                   AND s.status IN ('active', 'idle', 'stale')
                 ORDER BY l.id",
            )?;
            let rows = stmt.query_map(params![holder_session_id, now], |row| {
                row.get::<_, String>(0)
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let active_paths = active_paths
            .into_iter()
            .filter(|lease_path| crate::leases::paths_overlap(path, lease_path))
            .collect::<std::collections::BTreeSet<_>>();
        if active_paths.is_empty() {
            return Ok(false);
        }

        let release_reason = if outcome_kind == crate::events::LEASE_RELEASE_GRANTED {
            "request_granted"
        } else {
            "request_acked"
        };
        for lease_path in active_paths {
            record_lease_releases_in_tx(
                &tx,
                holder_session_id,
                Some(&lease_path),
                None,
                now,
                release_reason,
                false,
            )?;
            tx.execute(
                "UPDATE leases SET released_at = ?3
                 WHERE session_id = ?1 AND path = ?2 AND released_at IS NULL
                   AND (expires_at IS NULL OR expires_at > ?4)",
                params![holder_session_id, lease_path, now, now],
            )?;
        }
        let outcome_payload =
            crate::lease_requests::outcome_payload(request_id, path, outcome_reason);
        insert_event(
            &tx,
            now,
            outcome_kind,
            Some(holder_session_id),
            Some(&outcome_payload),
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// (Requester, event id, timestamp) in durable event order. Drive the
    /// lookup from the distinct requesters so SQLite can probe the session,
    /// kind and id index without reading or sorting terminal-event payloads.
    pub(crate) fn lease_request_closure_events_since(
        &self,
        after_event_id: i64,
        requester_ids: &[i64],
    ) -> Result<Vec<(i64, i64, i64)>, BrokerError> {
        let _span = crate::phase_telemetry::span("lease_request_closure_events");
        let mut stmt = self.conn.prepare(
            "SELECT e.session_id, e.id, e.ts
             FROM json_each(?6) AS requester CROSS JOIN events AS e
             WHERE e.session_id = requester.value
               AND e.kind IN (?2, ?3, ?4, ?5) AND e.id > ?1
             ORDER BY e.id",
        )?;
        let rows = stmt.query_map(
            params![
                after_event_id,
                "session.closed",
                "session.cleaned",
                "session.abandoned",
                crate::events::SESSION_FINISHED,
                serde_json::json!(requester_ids).to_string(),
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Retention: delete events strictly older than `before_ts_ms`,
    /// returning the number removed. Event ids stay strictly increasing
    /// forever (AUTOINCREMENT never reuses rowids), so existing `--since`
    /// cursors remain valid after a prune. This is an explicit operator
    /// action — the log is append-only in normal operation.
    pub fn prune_events_before(&mut self, before_ts_ms: i64) -> Result<usize, BrokerError> {
        let removed = self
            .conn
            .execute("DELETE FROM events WHERE ts < ?1", [before_ts_ms])?;
        Ok(removed)
    }
}
