//! Release checkpoint pins and delete collected rows.

use super::*;

impl BrokerStore {
    /// Closed sessions normally release this pin in their terminal
    /// transition. Rows returned here are legacy or crash-recovered pins that
    /// still need an explicit, reviewed GC plan before they can be released.
    pub fn gc_checkpoint_pin_candidates(&self) -> Result<Vec<GcCheckpointPinRelease>, BrokerError> {
        const REASON: &str = "accepted checkpoint pin remains after session close; releasing this broker pin does not remove committed work";
        let mut statement = self.conn.prepare(
            "SELECT s.id, s.accepted_queue_entry_id,
                    COALESCE(s.closed_at, s.updated_at),
                    COALESCE(
                        length(q.head_commit) + length(q.base_commit)
                          + COALESCE(length(q.merged_tree), 0)
                          + COALESCE(length(q.details_json), 0) + 96,
                        0
                    )
             FROM sessions s
             LEFT JOIN merge_queue q ON q.id = s.accepted_queue_entry_id
             WHERE s.status = 'cleaned'
               AND s.accepted_queue_entry_id IS NOT NULL
               AND NOT EXISTS (
                   SELECT 1 FROM gc_checkpoint_pin_releases r
                   WHERE r.session_id = s.id
                     AND r.queue_entry_id = s.accepted_queue_entry_id
               )
             ORDER BY COALESCE(s.closed_at, s.updated_at), s.id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(GcCheckpointPinRelease {
                session_id: row.get(0)?,
                queue_entry_id: row.get(1)?,
                recorded_at: row.get(2)?,
                estimated_bytes: row.get::<_, i64>(3)?.max(0) as u64,
                reason: REASON.into(),
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Release one reviewed legacy checkpoint pin without touching the queue,
    /// session provenance, Git refs, or any committed worktree files.
    pub fn release_gc_checkpoint_pin(
        &mut self,
        candidate: &GcCheckpointPinRelease,
    ) -> Result<bool, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO gc_checkpoint_pin_releases
                 (session_id, queue_entry_id, released_at)
             SELECT id, accepted_queue_entry_id, ?3
             FROM sessions
             WHERE id = ?1 AND status = 'cleaned'
               AND accepted_queue_entry_id = ?2",
            params![candidate.session_id, candidate.queue_entry_id, now],
        )?;
        if inserted == 0 {
            let already_released: bool = tx.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM gc_checkpoint_pin_releases
                     WHERE session_id = ?1 AND queue_entry_id = ?2
                 )",
                params![candidate.session_id, candidate.queue_entry_id],
                |row| row.get(0),
            )?;
            tx.commit()?;
            return Ok(already_released);
        }
        let payload = serde_json::json!({
            "session_id": candidate.session_id,
            "queue_entry_id": candidate.queue_entry_id,
            "committed_work_untouched": true,
            "reason": candidate.reason,
        })
        .to_string();
        insert_event(
            &tx,
            now,
            "gc.checkpoint_pin_released",
            Some(candidate.session_id),
            Some(&payload),
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn released_checkpoint_queue_entry(
        &self,
        session_id: i64,
    ) -> Result<Option<i64>, BrokerError> {
        self.conn
            .query_row(
                "SELECT queue_entry_id
                 FROM gc_checkpoint_pin_releases
                 WHERE session_id = ?1
                 ORDER BY released_at DESC, queue_entry_id DESC
                 LIMIT 1",
                [session_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// Delete one reviewed GC batch atomically after rechecking its current
    /// retention eligibility and complete candidate row contents in the same
    /// transaction. Missing rows are accepted for crash-idempotent journal
    /// replay; a present row without a matching content fingerprint fails closed.
    pub fn delete_gc_rows(
        &mut self,
        rows: &[crate::GcRowCandidate],
        event_cutoff: i64,
        gate_cutoff: i64,
        queue_cutoff: i64,
    ) -> Result<usize, BrokerError> {
        if rows.len() > crate::error::GC_ROW_DELETE_BATCH_SIZE {
            return Err(BrokerError::GcRowBatchTooLarge {
                requested: rows.len(),
                max: crate::error::GC_ROW_DELETE_BATCH_SIZE,
            });
        }
        let mut rows = rows.to_vec();
        rows.sort_by_key(|row| (row.kind, row.id));
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        let eligible = Self::gc_row_candidates_on(
            &tx,
            event_cutoff,
            gate_cutoff,
            queue_cutoff,
            Some(&rows),
            true,
        )?;
        let eligible_by_id = eligible
            .into_iter()
            .map(|candidate| ((candidate.kind, candidate.id), candidate))
            .collect::<BTreeMap<_, _>>();

        // Validate the complete batch before the first delete or checkpoint
        // pin release. A changed protection predicate must leave every row
        // untouched so the journal can be reviewed again.
        for row in &rows {
            let table = match row.kind {
                crate::GcRowKind::Event => "events",
                crate::GcRowKind::GateResult => "gate_results",
                crate::GcRowKind::Advisory => "advisories",
                crate::GcRowKind::EntryExposure => "entry_path_exposures",
                crate::GcRowKind::IntegrationReconciliationEntry => {
                    "integration_reconciliation_entries"
                }
                crate::GcRowKind::MergeQueue => "merge_queue",
            };
            match eligible_by_id.get(&(row.kind, row.id)) {
                Some(current) if current == row => {}
                Some(_) => {
                    return Err(BrokerError::GcRowEligibilityChanged {
                        kind: table.into(),
                        id: row.id,
                    });
                }
                None => {
                    let exists: bool = tx.query_row(
                        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id = ?1)"),
                        [row.id],
                        |record| record.get(0),
                    )?;
                    if exists {
                        return Err(BrokerError::GcRowEligibilityChanged {
                            kind: table.into(),
                            id: row.id,
                        });
                    }
                }
            }
        }

        let mut removed = 0_usize;
        for row in rows {
            if row.kind == crate::GcRowKind::MergeQueue {
                tx.execute(
                    "UPDATE sessions
                     SET accepted_queue_entry_id = NULL
                     WHERE accepted_queue_entry_id = ?1
                       AND EXISTS (
                           SELECT 1 FROM gc_checkpoint_pin_releases r
                           WHERE r.session_id = sessions.id
                             AND r.queue_entry_id = ?1
                       )",
                    [row.id],
                )?;
            }
            if row.kind == crate::GcRowKind::GateResult {
                tx.execute(
                    "INSERT OR IGNORE INTO gate_result_gc_permits (gate_result_id) VALUES (?1)",
                    [row.id],
                )?;
            }
            let table = match row.kind {
                crate::GcRowKind::Event => "events",
                crate::GcRowKind::GateResult => "gate_results",
                crate::GcRowKind::Advisory => "advisories",
                crate::GcRowKind::EntryExposure => "entry_path_exposures",
                crate::GcRowKind::IntegrationReconciliationEntry => {
                    "integration_reconciliation_entries"
                }
                crate::GcRowKind::MergeQueue => "merge_queue",
            };
            removed += tx.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [row.id])?;
            if row.kind == crate::GcRowKind::GateResult {
                tx.execute(
                    "DELETE FROM gate_result_gc_permits WHERE gate_result_id = ?1",
                    [row.id],
                )?;
            }
        }
        tx.commit()?;
        Ok(removed)
    }
}
