//! Record a command's outcome and audit.

use super::*;

impl super::super::BrokerStore {
    pub(crate) fn complete_guarded_exec_command(
        &mut self,
        session_id: i64,
        receipt_id: &str,
        command_outcome: &str,
        exit_code: Option<i32>,
        process_group_cleanup: &str,
    ) -> Result<(), BrokerError> {
        debug_assert!(matches!(
            command_outcome,
            "succeeded" | "failed" | "timed_out"
        ));
        debug_assert!(matches!(
            process_group_cleanup,
            "verified" | "unverified" | "unknown"
        ));
        let changed = self.conn.execute(
            "UPDATE guarded_exec_receipts
             SET phase = 'completed', command_outcome = ?1, exit_code = ?2,
                 ownership_audit = 'unknown', process_group_cleanup = ?3,
                 updated_at_ms = max(updated_at_ms, ?4)
             WHERE session_id = ?5 AND receipt_id = ?6
               AND phase IN ('starting', 'running')",
            params![
                command_outcome,
                exit_code,
                process_group_cleanup,
                super::super::now_ms(),
                session_id,
                receipt_id
            ],
        )?;
        if changed != 1 {
            return self.record_late_guarded_exec_outcome(
                session_id,
                receipt_id,
                command_outcome,
                exit_code,
                process_group_cleanup,
            );
        }
        self.prune_terminal_guarded_exec_receipts(session_id)
    }

    pub(crate) fn mark_guarded_exec_outcome_unknown(
        &mut self,
        session_id: i64,
        receipt_id: &str,
        process_group_cleanup: &str,
    ) -> Result<(), BrokerError> {
        debug_assert!(matches!(
            process_group_cleanup,
            "verified" | "unverified" | "unknown"
        ));
        let changed = self.conn.execute(
            "UPDATE guarded_exec_receipts
             SET phase = 'outcome_unknown', command_outcome = 'unknown',
                 ownership_audit = 'unknown', process_group_cleanup = ?1,
                 updated_at_ms = max(updated_at_ms, ?2)
             WHERE session_id = ?3 AND receipt_id = ?4
               AND phase IN ('starting', 'running')",
            params![
                process_group_cleanup,
                super::super::now_ms(),
                session_id,
                receipt_id
            ],
        )?;
        if changed != 1 {
            return self.record_late_guarded_exec_outcome(
                session_id,
                receipt_id,
                "outcome_unknown",
                None,
                process_group_cleanup,
            );
        }
        if process_group_cleanup == "verified" {
            self.prune_terminal_guarded_exec_receipts(session_id)?;
        }
        Ok(())
    }

    pub(crate) fn finish_guarded_exec_audit(
        &mut self,
        session_id: i64,
        receipt_id: &str,
        ownership_audit: &str,
    ) -> Result<(), BrokerError> {
        debug_assert!(matches!(ownership_audit, "passed" | "failed"));
        self.transition_guarded_exec_receipt(
            "UPDATE guarded_exec_receipts
             SET ownership_audit = ?1, updated_at_ms = max(updated_at_ms, ?2)
             WHERE session_id = ?3 AND receipt_id = ?4
               AND phase IN ('completed', 'outcome_unknown')",
            params![
                ownership_audit,
                super::super::now_ms(),
                session_id,
                receipt_id
            ],
        )
    }
}
