//! Open a receipt and record that the command started or did not.

use super::*;

impl super::super::BrokerStore {
    /// Commit the pre-dispatch record. A failure here must stop the command
    /// before any child is spawned.
    pub(crate) fn begin_guarded_exec_receipt(
        &mut self,
        session_id: i64,
    ) -> Result<String, BrokerError> {
        let now = super::super::now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        prune_terminal_guarded_exec_receipts(&tx, session_id)?;
        let previous_created_at: i64 = tx.query_row(
            "SELECT COALESCE(MAX(created_at_ms), 0)
             FROM guarded_exec_receipts WHERE session_id = ?1",
            [session_id],
            |row| row.get(0),
        )?;
        let created_at = now.max(previous_created_at.saturating_add(1));
        let receipt_id = tx.query_row(
            "INSERT INTO guarded_exec_receipts (
                 receipt_id, session_id, phase, command_outcome, exit_code,
                 ownership_audit, process_group_cleanup, created_at_ms, updated_at_ms,
                 boot_id
             ) VALUES (
                 lower(hex(randomblob(16))), ?1, 'starting', 'unknown', NULL,
                 'not_run', 'unknown', ?2, ?2, ?3
             )
             RETURNING receipt_id",
            params![session_id, created_at, crate::host_boot::boot_id()],
            |row| row.get(0),
        )?;
        tx.commit()?;
        Ok(receipt_id)
    }

    pub(crate) fn mark_guarded_exec_running(
        &mut self,
        session_id: i64,
        receipt_id: &str,
    ) -> Result<(), BrokerError> {
        self.transition_guarded_exec_receipt(
            "UPDATE guarded_exec_receipts
             SET phase = 'running', updated_at_ms = max(updated_at_ms, ?1)
             WHERE session_id = ?2 AND receipt_id = ?3 AND phase = 'starting'",
            params![super::super::now_ms(), session_id, receipt_id],
        )
    }

    pub(crate) fn mark_guarded_exec_not_started(
        &mut self,
        session_id: i64,
        receipt_id: &str,
    ) -> Result<(), BrokerError> {
        self.transition_guarded_exec_receipt(
            "UPDATE guarded_exec_receipts
             SET phase = 'not_started', command_outcome = 'not_started',
                 exit_code = NULL, ownership_audit = 'not_run',
                 process_group_cleanup = 'not_applicable',
                 updated_at_ms = max(updated_at_ms, ?1)
             WHERE session_id = ?2 AND receipt_id = ?3 AND phase = 'starting'",
            params![super::super::now_ms(), session_id, receipt_id],
        )?;
        self.prune_terminal_guarded_exec_receipts(session_id)
    }
}
