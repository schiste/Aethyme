//! Move a session's checkpoint and prepare reconciliation.

use super::*;

impl BrokerStore {
    /// Move a reviewed session ownership checkpoint and journal the exact
    /// transition in one SQLite transaction. Git preservation happens before
    /// this call, so a database failure can only leave an extra safe ref.
    pub fn reanchor_session_checkpoint(
        &mut self,
        session_id: i64,
        expected_old: &str,
        new_checkpoint: &str,
        event_payload: &str,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let actual = tx
            .query_row(
                "SELECT accepted_session_head FROM sessions WHERE id = ?1",
                [session_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .ok_or(BrokerError::SessionNotFound(session_id))?;
        if actual.as_deref() != Some(expected_old) {
            return Err(BrokerError::SessionCheckpointChanged {
                session_id,
                expected: expected_old.to_string(),
                actual: actual.unwrap_or_else(|| "<missing>".into()),
            });
        }
        let updated = tx.execute(
            "UPDATE sessions
             SET accepted_session_head = ?2, diff_base = ?2,
                 updated_at = MAX(updated_at + 1, ?3), last_activity_at = ?3
             WHERE id = ?1 AND accepted_session_head = ?4",
            params![session_id, new_checkpoint, now, expected_old],
        )?;
        if updated != 1 {
            return Err(BrokerError::SessionCheckpointChanged {
                session_id,
                expected: expected_old.to_string(),
                actual: "<changed concurrently>".into(),
            });
        }
        insert_event(
            &tx,
            now,
            crate::events::SESSION_CHECKPOINT_REANCHORED,
            Some(session_id),
            Some(event_payload),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Advance the durable session baseline after a successful explicit
    /// rebase. Future repairs must only replay work created after this base.
    pub fn set_session_diff_base(
        &mut self,
        session_id: i64,
        diff_base: &str,
    ) -> Result<(), BrokerError> {
        self.conn.execute(
            "UPDATE sessions SET diff_base = ?2, updated_at = ?3 WHERE id = ?1",
            params![session_id, diff_base, now_ms()],
        )?;
        Ok(())
    }

    /// Persist the complete reconciliation plan before moving its Git ref.
    /// This is phase one of the crash-recoverable ref/database update.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_integration_reconciliation(
        &mut self,
        branch: &str,
        upstream_ref: &str,
        local_main: &str,
        old_integration: &str,
        upstream_commit: &str,
        new_integration: &str,
        plan_digest: &str,
        updates: &[ReconciliationQueueUpdate],
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO integration_reconciliation_intent
                (id, branch, upstream_ref, local_main_commit,
                 old_integration, upstream_commit, new_integration, plan_digest, created_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                branch,
                upstream_ref,
                local_main,
                old_integration,
                upstream_commit,
                new_integration,
                plan_digest,
                now,
            ],
        )?;
        for update in updates {
            tx.execute(
                "INSERT INTO integration_reconciliation_intent_entries
                    (queue_entry_id, status, merged_tree, details_json,
                     classification, old_merge_commit, upstream_landing,
                     replayed_commit)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    update.queue_entry_id,
                    update.status.as_str(),
                    update.merged_tree,
                    update.details_json,
                    update.classification,
                    update.old_merge_commit,
                    update.upstream_landing,
                    update.replayed_commit,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn prepared_integration_reconciliation(
        &self,
    ) -> Result<Option<PreparedIntegrationReconciliation>, BrokerError> {
        self.conn
            .query_row(
                "SELECT branch, upstream_ref, local_main_commit,
                        old_integration, upstream_commit, new_integration, plan_digest
                 FROM integration_reconciliation_intent WHERE id = 1",
                [],
                |row| {
                    Ok(PreparedIntegrationReconciliation {
                        branch: row.get(0)?,
                        upstream_ref: row.get(1)?,
                        local_main: row.get(2)?,
                        old_integration: row.get(3)?,
                        upstream_commit: row.get(4)?,
                        new_integration: row.get(5)?,
                        plan_digest: row.get(6)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }
}
