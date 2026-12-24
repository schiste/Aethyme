//! Read guarded exec receipts.

use super::*;

impl super::super::BrokerStore {
    pub(crate) fn guarded_exec_receipt(
        &self,
        session_id: i64,
        receipt_id: &str,
    ) -> Result<Option<GuardedExecReceipt>, BrokerError> {
        let mut receipt = self
            .conn
            .query_row(
                "SELECT receipt_id, session_id, phase, command_outcome, exit_code,
                        ownership_audit, process_group_cleanup, created_at_ms, updated_at_ms
                 FROM guarded_exec_receipts
                 WHERE session_id = ?1 AND receipt_id = ?2",
                params![session_id, receipt_id],
                guarded_exec_receipt_from_row,
            )
            .optional()
            .map_err(BrokerError::from)?;
        if let Some(receipt) = receipt.as_mut() {
            self.load_helper_observation(receipt)?;
        }
        Ok(receipt)
    }

    pub(crate) fn guarded_exec_receipts(
        &self,
        session_id: i64,
        limit: u32,
    ) -> Result<Vec<GuardedExecReceipt>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT receipt_id, session_id, phase, command_outcome, exit_code,
                    ownership_audit, process_group_cleanup, created_at_ms, updated_at_ms
             FROM guarded_exec_receipts
             WHERE session_id = ?1
             ORDER BY created_at_ms DESC, receipt_id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![session_id, limit.clamp(1, MAX_RECEIPT_LIST_LIMIT)],
            guarded_exec_receipt_from_row,
        )?;
        let mut receipts = rows.collect::<Result<Vec<_>, _>>()?;
        for receipt in &mut receipts {
            self.load_helper_observation(receipt)?;
        }
        Ok(receipts)
    }
}

fn guarded_exec_receipt_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<GuardedExecReceipt> {
    let phase: String = row.get(2)?;
    let command_outcome: String = row.get(3)?;
    let process_group_cleanup: String = row.get(6)?;
    let process_revalidation =
        if matches!(phase.as_str(), "starting" | "running" | "outcome_unknown")
            || matches!(process_group_cleanup.as_str(), "unverified" | "unknown")
        {
            "not_revalidated"
        } else {
            "not_applicable"
        };
    Ok(GuardedExecReceipt {
        helper_observation: None,
        receipt_id: row.get(0)?,
        session_id: row.get(1)?,
        phase,
        command_outcome,
        exit_code: row.get(4)?,
        ownership_audit: row.get(5)?,
        process_group_cleanup,
        process_revalidation: process_revalidation.into(),
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}
