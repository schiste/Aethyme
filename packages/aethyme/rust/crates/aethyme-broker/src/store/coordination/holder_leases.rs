//! Leases of a session's holder and what depends on them.

use super::*;

impl BrokerStore {
    /// Check one session's unreleased, unexpired lease rows at a single time.
    ///
    /// This intentionally does not filter by session status: finish calls the
    /// check after closing the session to verify that its close transaction
    /// released the leases.
    pub fn has_unreleased_unexpired_lease_for_session_at(
        &self,
        session_id: i64,
        now: i64,
    ) -> Result<bool, BrokerError> {
        self.conn
            .query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM leases
                     WHERE session_id = ?1
                       AND released_at IS NULL
                       AND (expires_at IS NULL OR expires_at > ?2)
                 )",
                params![session_id, now],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }

    /// Return only the unreleased, unexpired lease rows owned by `session_ids`
    /// at one caller-supplied snapshot time, regardless of session status.
    ///
    /// Cleanup uses this after confirming its candidate sessions are closed:
    /// the general active-lease view intentionally filters those sessions
    /// out, while a retained row must still be classified for unknown/stale
    /// holder evidence. Chunks stay below SQLite's older 999-variable limit.
    pub(crate) fn unreleased_unexpired_leases_for_sessions_at(
        &self,
        session_ids: &[i64],
        now: i64,
    ) -> Result<Vec<Lease>, BrokerError> {
        const SESSION_ID_CHUNK: usize = 900;

        let mut session_ids = session_ids.to_vec();
        session_ids.sort_unstable();
        session_ids.dedup();
        let mut leases = Vec::new();
        for session_ids in session_ids.chunks(SESSION_ID_CHUNK) {
            let placeholders = std::iter::repeat_n("?", session_ids.len())
                .collect::<Vec<_>>()
                .join(", ");
            let now_parameter = session_ids.len() + 1;
            let sql = format!(
                "{LEASE_SELECT}
                 WHERE session_id IN ({placeholders})
                   AND released_at IS NULL
                   AND (expires_at IS NULL OR expires_at > ?{now_parameter})
                 ORDER BY id"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            let parameters = session_ids.iter().copied().chain(std::iter::once(now));
            let rows = stmt.query_map(rusqlite::params_from_iter(parameters), lease_from_row)?;
            for row in rows {
                leases.push(row??);
            }
        }
        leases.sort_by_key(|lease| lease.id);
        Ok(leases)
    }

    /// Record exact-holder absence only if the binding is still current and
    /// no gone event has already been recorded for it. The immediate
    /// transaction makes the binding check and event append one conditional
    /// write; zero busy timeout lets maintenance defer instead of waiting on
    /// another writer.
    pub(crate) fn record_session_holder_gone_for_binding(
        &mut self,
        session_id: i64,
        binding_event_id: i64,
        holder: &crate::session_holder::AgentProcess,
    ) -> Result<bool, BrokerError> {
        self.conn.busy_timeout(std::time::Duration::ZERO)?;
        let result = (|| {
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current_binding: Option<i64> = tx
                .query_row(
                    "SELECT id FROM events
                     WHERE session_id = ?1 AND kind = 'session.holder_bound'
                     ORDER BY id DESC LIMIT 1",
                    [session_id],
                    |row| row.get(0),
                )
                .optional()?;
            if current_binding != Some(binding_event_id) {
                tx.commit()?;
                return Ok(false);
            }
            let latest_gone: Option<(i64, Option<String>)> = tx
                .query_row(
                    "SELECT id, payload_json FROM events
                     WHERE session_id = ?1 AND kind = 'session.holder_gone'
                     ORDER BY id DESC LIMIT 1",
                    [session_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if latest_gone.is_some_and(|(id, payload)| {
                id > binding_event_id
                    && payload
                        .as_deref()
                        .and_then(|payload| {
                            serde_json::from_str::<crate::session_holder::AgentProcess>(payload)
                                .ok()
                        })
                        .is_some_and(|recorded| &recorded == holder)
            }) {
                tx.commit()?;
                return Ok(false);
            }
            let payload_json = crate::events::session_holder_gone_payload(holder);
            insert_event(
                &tx,
                now_ms(),
                "session.holder_gone",
                Some(session_id),
                Some(&payload_json),
            )?;
            tx.commit()?;
            Ok(true)
        })();
        let result = match result {
            Err(BrokerError::Sqlite(error))
                if matches!(
                    error.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Err(BrokerError::SessionRetirementDatabaseBusy)
            }
            result => result,
        };
        crate::db_busy::install_handler(&self.conn, &self.path)?;
        result
    }

    /// Resolve publication advisories only after their affected session no
    /// longer has a live lease overlapping the advisory paths. Acknowledged
    /// advisories still complete their lifecycle once the condition clears.
    pub(crate) fn resolve_entry_advisories_without_active_leases(
        &mut self,
        queue_entry_ids: &[i64],
        evidence: &str,
    ) -> Result<Vec<Advisory>, BrokerError> {
        let queue_entry_ids = queue_entry_ids
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        let active_leases = self.active_leases()?;
        let advisory_ids = self
            .advisories(true)?
            .into_iter()
            .filter(|advisory| advisory.resolution_state != AdvisoryResolutionState::Resolved)
            .filter(|advisory| {
                advisory
                    .queue_entry_id
                    .is_some_and(|entry_id| queue_entry_ids.contains(&entry_id))
            })
            .filter(|advisory| {
                !active_leases.iter().any(|lease| {
                    Some(lease.session_id) == advisory.session_id
                        && advisory
                            .paths
                            .iter()
                            .any(|path| crate::leases::paths_overlap(path, &lease.path))
                })
            })
            .map(|advisory| advisory.id)
            .collect::<Vec<_>>();
        let now = now_ms();
        let tx = self.conn.transaction()?;
        for advisory_id in &advisory_ids {
            tx.execute(
                "UPDATE advisories
                 SET resolution_state = 'resolved', resolved_at = ?2,
                     resolution_evidence = ?3
                 WHERE id = ?1 AND resolution_state IN ('outstanding', 'acknowledged')",
                params![advisory_id, now, evidence],
            )?;
            tx.execute(
                "UPDATE advisory_delivery_metrics
                 SET acted_at = COALESCE(acted_at, ?2), action = 'publication_resolved'
                 WHERE advisory_id = ?1",
                params![advisory_id, now],
            )?;
        }
        tx.commit()?;
        advisory_ids
            .into_iter()
            .filter_map(|id| self.advisory(id).transpose())
            .collect()
    }
}
