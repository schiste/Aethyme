//! Finalize or abort integration reconciliation.

use super::*;

impl BrokerStore {
    /// Phase two: apply all queue rows, audit rows, and events and remove
    /// the durable intent in the same SQLite transaction.
    pub(crate) fn finalize_integration_reconciliation(&mut self) -> Result<(), BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let prepared = tx.query_row(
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
        )?;
        let raw_updates = {
            let mut stmt = tx.prepare(
                "SELECT queue_entry_id, status, merged_tree, details_json,
                        classification, old_merge_commit, upstream_landing,
                        replayed_commit
                 FROM integration_reconciliation_intent_entries
                 ORDER BY queue_entry_id",
            )?;
            stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        let updates = raw_updates
            .into_iter()
            .map(
                |(
                    queue_entry_id,
                    status,
                    merged_tree,
                    details_json,
                    classification,
                    old_merge_commit,
                    upstream_landing,
                    replayed_commit,
                )| {
                    Ok(ReconciliationQueueUpdate {
                        queue_entry_id,
                        status: MergeStatus::parse(&status)?,
                        merged_tree,
                        details_json,
                        classification,
                        old_merge_commit,
                        upstream_landing,
                        replayed_commit,
                    })
                },
            )
            .collect::<Result<Vec<_>, BrokerError>>()?;

        tx.execute(
            "INSERT INTO integration_reconciliations
                (upstream_ref, local_main_commit, old_integration,
                 upstream_commit, new_integration, plan_digest, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                prepared.upstream_ref,
                prepared.local_main,
                prepared.old_integration,
                prepared.upstream_commit,
                prepared.new_integration,
                prepared.plan_digest,
                now,
            ],
        )?;
        let reconciliation_id = tx.last_insert_rowid();
        for update in updates {
            let session_id: i64 = tx.query_row(
                "SELECT session_id FROM merge_queue WHERE id = ?1",
                [update.queue_entry_id],
                |row| row.get(0),
            )?;
            tx.execute(
                "UPDATE merge_queue
                 SET status = ?2,
                     merged_tree = COALESCE(?3, merged_tree),
                     details_json = ?4,
                     updated_at = ?5
                 WHERE id = ?1",
                params![
                    update.queue_entry_id,
                    update.status.as_str(),
                    update.merged_tree,
                    update.details_json,
                    now,
                ],
            )?;
            if update.status == MergeStatus::ExternallyLanded {
                insert_event(
                    &tx,
                    now,
                    "merge.externally_landed",
                    Some(session_id),
                    Some(&update.details_json),
                )?;
                let resolution_sha = update
                    .upstream_landing
                    .as_deref()
                    .unwrap_or(&prepared.upstream_commit);
                let resolution_evidence = format!(
                    "integration reconciliation classified queue entry {} as {} against {} at {}",
                    update.queue_entry_id,
                    update.classification,
                    prepared.upstream_ref,
                    prepared.upstream_commit
                );
                let resolved = tx.execute(
                    "UPDATE entry_path_exposures
                     SET state = 'resolved', resolved_at = ?2,
                         resolution_kind = 'external_reconciliation',
                         resolution_sha = ?3, resolution_evidence = ?4
                     WHERE queue_entry_id = ?1 AND state = 'outstanding'",
                    params![
                        update.queue_entry_id,
                        now,
                        resolution_sha,
                        resolution_evidence
                    ],
                )?;
                if resolved > 0 {
                    tx.execute(
                        "UPDATE advisories
                         SET resolution_state = 'resolved', resolved_at = ?2,
                             resolution_evidence = ?3
                         WHERE queue_entry_id = ?1 AND resolution_state = 'outstanding'",
                        params![update.queue_entry_id, now, resolution_evidence],
                    )?;
                    tx.execute(
                        "UPDATE advisory_delivery_metrics
                         SET acted_at = COALESCE(acted_at, ?2),
                             action = 'publication_resolved'
                         WHERE advisory_id IN (
                             SELECT id FROM advisories WHERE queue_entry_id = ?1
                         )",
                        params![update.queue_entry_id, now],
                    )?;
                }
            } else if update.status == MergeStatus::Promoted
                && let Some(replayed_commit) = update.replayed_commit.as_deref()
            {
                // A reconciliation rebase can change commit identity without
                // ending publication exposure. Retarget the same entry-level
                // record and leave its state outstanding.
                tx.execute(
                    "UPDATE entry_path_exposures
                     SET promotion_sha = ?2
                     WHERE queue_entry_id = ?1 AND state = 'outstanding'",
                    params![update.queue_entry_id, replayed_commit],
                )?;
            }
            tx.execute(
                "INSERT INTO integration_reconciliation_entries
                    (reconciliation_id, queue_entry_id, classification,
                     old_merge_commit, upstream_landing, replayed_commit,
                     details_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    reconciliation_id,
                    update.queue_entry_id,
                    update.classification,
                    update.old_merge_commit,
                    update.upstream_landing,
                    update.replayed_commit,
                    update.details_json,
                ],
            )?;
        }
        tx.execute("DELETE FROM integration_reconciliation_intent_entries", [])?;
        tx.execute(
            "DELETE FROM integration_reconciliation_intent WHERE id = 1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn abort_integration_reconciliation(&mut self) -> Result<(), BrokerError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM integration_reconciliation_intent_entries", [])?;
        tx.execute(
            "DELETE FROM integration_reconciliation_intent WHERE id = 1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }
}
