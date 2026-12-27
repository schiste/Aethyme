//! Settle receipts left by dead or late commands.

use super::*;

impl super::super::BrokerStore {
    /// Settle this session's receipts whose command provably died with an
    /// earlier boot ([`DEAD_RECEIPT_SQL`]) as `completed` with an `unknown`
    /// outcome, audit and cleanup, a combination no live command writes, and
    /// record why in a `guarded_exec.receipt_abandoned` event. Callers run
    /// this only once the session has closed, so a session that stays open
    /// keeps its receipts untouched. `outcome_unknown` receipts are never
    /// settled. Returns how many receipts were settled.
    pub(crate) fn abandon_dead_guarded_exec_receipts(
        &mut self,
        session_id: i64,
        evidence: &crate::host_boot::BootEvidence,
    ) -> Result<usize, BrokerError> {
        let now = super::super::now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let dead = {
            let mut stmt = tx.prepare(&format!(
                "SELECT receipt_id, phase, updated_at_ms, boot_id FROM guarded_exec_receipts
                 WHERE session_id = ?1 AND {DEAD_RECEIPT_SQL}
                 ORDER BY created_at_ms, receipt_id"
            ))?;
            let rows = stmt.query_map(
                params![session_id, evidence.boot_id, evidence.cutoff_ms],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut settled = 0;
        for (receipt_id, previous_phase, updated_at_ms, receipt_boot_id) in dead {
            let changed = tx.execute(
                "UPDATE guarded_exec_receipts
                 SET phase = 'completed', command_outcome = 'unknown', exit_code = NULL,
                     ownership_audit = 'unknown', process_group_cleanup = 'unknown',
                     updated_at_ms = max(updated_at_ms, ?1)
                 WHERE session_id = ?2 AND receipt_id = ?3 AND phase = ?4
                   AND updated_at_ms = ?5",
                params![now, session_id, receipt_id, previous_phase, updated_at_ms],
            )?;
            if changed != 1 {
                continue;
            }
            super::super::insert_event(
                &tx,
                now,
                crate::events::GUARDED_EXEC_RECEIPT_ABANDONED,
                Some(session_id),
                Some(&crate::events::guarded_exec_receipt_abandoned_payload(
                    &receipt_id,
                    &previous_phase,
                    updated_at_ms,
                    receipt_boot_id.as_deref(),
                    evidence,
                )),
            )?;
            settled += 1;
        }
        tx.commit()?;
        Ok(settled)
    }

    /// As above, additionally not counting the coordinated operations in
    /// `orphaned_operation_ids` (rows the caller proved left behind by a
    /// gone owner) and, with `ignore_lost_outcomes`, the `outcome_unknown`
    /// receipts of an earlier boot ([`LOST_OUTCOME_SQL`]; never a coordinated
    /// operation). Only the keep decision changes; the rows are untouched.
    pub(crate) fn session_has_unresolved_operations_excluding(
        &self,
        session_id: i64,
        evidence: &crate::host_boot::BootEvidence,
        stale_before_ms: Option<i64>,
        orphaned_operation_ids: &[i64],
        ignore_lost_outcomes: bool,
    ) -> Result<bool, BrokerError> {
        let orphaned = serde_json::to_string(orphaned_operation_ids)
            .expect("operation ids serialize as a JSON array");
        self.conn
            .query_row(
                &format!(
                    "SELECT EXISTS(
                        SELECT 1 FROM coordinated_operations
                        WHERE session_id = ?1 AND effect <> 'read'
                          AND status IN ('prepared', 'running', 'outcome_unknown')
                          AND id NOT IN (SELECT value FROM json_each(?5))
                     ) OR EXISTS(
                        SELECT 1 FROM guarded_exec_receipts
                        WHERE session_id = ?1
                          AND phase IN ('starting', 'running', 'outcome_unknown')
                          AND NOT ({DEAD_RECEIPT_SQL})
                          AND NOT (?6 AND {LOST_OUTCOME_SQL})
                          AND NOT (?4 IS NOT NULL
                                   AND phase IN ('starting', 'running')
                                   AND updated_at_ms < ?4)
                     )"
                ),
                params![
                    session_id,
                    evidence.boot_id,
                    evidence.cutoff_ms,
                    stale_before_ms,
                    orphaned,
                    ignore_lost_outcomes
                ],
                |row| row.get(0),
            )
            .map_err(BrokerError::from)
    }

    /// The command of a receipt that was settled as abandoned reports its
    /// outcome after all: keep the settled row and record the outcome as a
    /// `guarded_exec.receipt_late_outcome` event, so it is never lost. Any
    /// other reason the transition matched no row stays an error.
    pub(super) fn record_late_guarded_exec_outcome(
        &mut self,
        session_id: i64,
        receipt_id: &str,
        command_outcome: &str,
        exit_code: Option<i32>,
        process_group_cleanup: &str,
    ) -> Result<(), BrokerError> {
        let abandoned: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM guarded_exec_receipts
                 WHERE session_id = ?1 AND receipt_id = ?2
                   AND phase = 'completed' AND command_outcome = 'unknown')",
            params![session_id, receipt_id],
            |row| row.get(0),
        )?;
        if !abandoned {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        super::super::insert_event(
            &self.conn,
            super::super::now_ms(),
            crate::events::GUARDED_EXEC_RECEIPT_LATE_OUTCOME,
            Some(session_id),
            Some(&crate::events::guarded_exec_receipt_late_outcome_payload(
                receipt_id,
                command_outcome,
                exit_code,
                process_group_cleanup,
            )),
        )?;
        Ok(())
    }

    pub(super) fn transition_guarded_exec_receipt(
        &mut self,
        sql: &str,
        values: impl rusqlite::Params,
    ) -> Result<(), BrokerError> {
        if self.conn.execute(sql, values)? != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        Ok(())
    }
}
