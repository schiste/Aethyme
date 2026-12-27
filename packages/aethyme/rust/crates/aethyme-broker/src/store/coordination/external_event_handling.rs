//! Route external events to owners.

use super::*;

impl BrokerStore {
    pub(crate) fn complete_external_event_advisory(
        &mut self,
        event_id: i64,
        advisory_id: i64,
    ) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE external_coordination_events
             SET status = 'advisory_created', advisory_id = ?2
             WHERE id = ?1 AND status = 'pending_advisory'
               AND (advisory_id IS NULL OR advisory_id = ?2)",
            params![event_id, advisory_id],
        )?;
        let session_id = tx.query_row(
            "SELECT session_id FROM external_coordination_events WHERE id = ?1",
            [event_id],
            |row| row.get::<_, Option<i64>>(0),
        )?;
        let payload = serde_json::json!({
            "external_event_id": event_id,
            "advisory_id": advisory_id,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "external_event.advisory_created",
            session_id,
            Some(&payload),
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn prepare_external_event_assignment(
        &mut self,
        event_id: i64,
        session_id: i64,
        reason_digest: &str,
        now: i64,
    ) -> Result<(), BrokerError> {
        let changed = self.conn.execute(
            "UPDATE external_coordination_events
             SET status = 'pending_advisory', session_id = ?2,
                 queue_entry_id = NULL, reconciled_at = ?3,
                 reconciliation_kind = 'assigned',
                 reconciliation_reason_digest = ?4
             WHERE id = ?1 AND status NOT IN ('advisory_created', 'ignored')",
            params![event_id, session_id, now, reason_digest],
        )?;
        if changed == 0 {
            return Err(BrokerError::ExternalEventNotFound(event_id));
        }
        Ok(())
    }

    pub(crate) fn ignore_external_event(
        &mut self,
        event_id: i64,
        reason_digest: &str,
        now: i64,
    ) -> Result<(), BrokerError> {
        let changed = self.conn.execute(
            "UPDATE external_coordination_events
             SET status = 'ignored', reconciled_at = ?2,
                 reconciliation_kind = 'ignored',
                 reconciliation_reason_digest = ?3
             WHERE id = ?1 AND status NOT IN ('advisory_created', 'ignored')",
            params![event_id, now, reason_digest],
        )?;
        if changed == 0 {
            return Err(BrokerError::ExternalEventNotFound(event_id));
        }
        Ok(())
    }

    pub(crate) fn external_event_ownership_candidates(
        &self,
        commit_sha: &str,
    ) -> Result<Vec<crate::ExternalEventOwnershipCandidate>, BrokerError> {
        let mut statement = self.conn.prepare(
            "SELECT id, NULL, 'adopted_head' FROM sessions WHERE adopted_head = ?1
             UNION ALL
             SELECT id, accepted_queue_entry_id, 'accepted_session_head'
               FROM sessions WHERE accepted_session_head = ?1
             UNION ALL
             SELECT id, accepted_queue_entry_id, 'accepted_integration_commit'
               FROM sessions WHERE accepted_integration_commit = ?1
             UNION ALL
             SELECT session_id, id, 'queue_head' FROM merge_queue WHERE head_commit = ?1
             UNION ALL
             SELECT q.session_id, x.queue_entry_id, 'promotion_commit'
               FROM entry_path_exposures x
               JOIN merge_queue q ON q.id = x.queue_entry_id
              WHERE x.promotion_sha = ?1
             ORDER BY 1, 2, 3",
        )?;
        let rows = statement.query_map([commit_sha], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let rows = rows.collect::<Result<Vec<_>, _>>()?;
        Ok(aggregate_ownership_candidates(rows))
    }
}
