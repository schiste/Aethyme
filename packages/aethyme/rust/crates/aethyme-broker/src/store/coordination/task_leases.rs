//! Task lease heartbeat and downgrade.

use super::*;

impl BrokerStore {
    /// Touch activity and renew or upgrade the task lease only for the exact
    /// current holder. The caller must already hold the session's shared
    /// operation guard; this transaction makes the holder comparison and the
    /// appended event one CAS against concurrent rebinds.
    pub(crate) fn heartbeat_session_task_lease(
        &mut self,
        session_id: i64,
        caller: &crate::session_holder::AgentProcess,
        at_ms: i64,
    ) -> Result<crate::session_holder::TaskLeaseHeartbeat, BrokerError> {
        if session_id <= 0 {
            return Err(BrokerError::SessionNotFound(session_id));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: Option<(String, String)> = tx
            .query_row(
                "SELECT status, cleanup_state FROM sessions WHERE id = ?1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((status, cleanup_state)) = state else {
            return Err(BrokerError::SessionNotFound(session_id));
        };
        if cleanup_state != "open" || status == "cleaned" {
            return Err(BrokerError::SessionNotOpen(session_id));
        }
        let event = tx
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_HOLDER_BOUND],
                event_from_row,
            )
            .optional()?;
        let Some(event) = event else {
            return Ok(crate::session_holder::TaskLeaseHeartbeat::NotHolder);
        };
        let Some(payload_text) = event.payload_json.as_deref() else {
            return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
        };
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload_text) else {
            return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
        };
        let Ok(bound_holder) =
            serde_json::from_value::<crate::session_holder::AgentProcess>(payload.clone())
        else {
            return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
        };
        if &bound_holder != caller {
            return Ok(crate::session_holder::TaskLeaseHeartbeat::NotHolder);
        }
        let lease_present = payload.get("task_lease").is_some();
        let supported_lease = payload
            .get("task_lease")
            .cloned()
            .and_then(|value| {
                serde_json::from_value::<crate::session_holder::TaskLease>(value).ok()
            })
            .filter(|lease| lease.is_supported());
        let heartbeat = if !lease_present {
            crate::session_holder::TaskLeaseHeartbeat::Upgraded
        } else if supported_lease.is_none() {
            // A present but malformed or future-version field is not a legacy
            // binding. Preserve it as process-lifetime protection.
            return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
        } else if crate::session_holder::task_lease_renewal_due(&event, at_ms) {
            crate::session_holder::TaskLeaseHeartbeat::Renewed
        } else {
            crate::session_holder::TaskLeaseHeartbeat::Current
        };

        if matches!(
            heartbeat,
            crate::session_holder::TaskLeaseHeartbeat::Upgraded
                | crate::session_holder::TaskLeaseHeartbeat::Renewed
        ) {
            let Some(payload) =
                crate::events::session_holder_task_lease_heartbeat_payload(&payload)
            else {
                return Ok(crate::session_holder::TaskLeaseHeartbeat::LegacyProtected);
            };
            insert_event(
                &tx,
                at_ms,
                crate::events::SESSION_HOLDER_BOUND,
                Some(session_id),
                Some(&payload),
            )?;
        }
        tx.execute(
            "UPDATE sessions
             SET last_activity_at = MAX(last_activity_at, ?2),
                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1 AND cleanup_state = 'open' AND status != 'cleaned'",
            params![session_id, at_ms, now_ms()],
        )?;
        tx.commit()?;
        Ok(heartbeat)
    }

    /// Remove age-expiry authority before a session command whose child
    /// lifetime is not covered by a durable operation witness. The exact
    /// current holder remains protected by the legacy process-lifetime rule.
    pub(crate) fn downgrade_session_task_lease_for_holder(
        &mut self,
        session_id: i64,
        caller: Option<&crate::session_holder::AgentProcess>,
        at_ms: i64,
    ) -> Result<crate::session_holder::TaskLeaseDowngrade, BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: Option<(String, String)> = tx
            .query_row(
                "SELECT status, cleanup_state FROM sessions WHERE id = ?1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((status, cleanup_state)) = state else {
            return Err(BrokerError::SessionNotFound(session_id));
        };
        if cleanup_state != "open" || status == "cleaned" {
            return Err(BrokerError::SessionNotOpen(session_id));
        }
        let event = tx
            .query_row(
                "SELECT id, schema_version, ts, kind, session_id, payload_json
                 FROM events
                 WHERE session_id = ?1 AND kind = ?2
                 ORDER BY id DESC LIMIT 1",
                params![session_id, crate::events::SESSION_HOLDER_BOUND],
                event_from_row,
            )
            .optional()?;
        let Some(event) = event else {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotFinite);
        };
        let Some(payload_text) = event.payload_json.as_deref() else {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotFinite);
        };
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload_text) else {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotFinite);
        };
        let Ok(bound_holder) =
            serde_json::from_value::<crate::session_holder::AgentProcess>(payload.clone())
        else {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotFinite);
        };
        if payload.get("task_lease").is_none() {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotFinite);
        }
        if caller != Some(&bound_holder) {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotHolder);
        }
        let Some(legacy_payload) =
            crate::events::session_holder_task_lease_downgraded_payload(&payload)
        else {
            return Ok(crate::session_holder::TaskLeaseDowngrade::NotHolder);
        };
        insert_event(
            &tx,
            at_ms,
            crate::events::SESSION_HOLDER_BOUND,
            Some(session_id),
            Some(&legacy_payload),
        )?;
        tx.execute(
            "UPDATE sessions
             SET last_activity_at = MAX(last_activity_at, ?2),
                 updated_at = MAX(updated_at + 1, ?3)
             WHERE id = ?1 AND cleanup_state = 'open' AND status != 'cleaned'",
            params![session_id, at_ms, now_ms()],
        )?;
        tx.commit()?;
        Ok(crate::session_holder::TaskLeaseDowngrade::Downgraded)
    }
}
