//! Drop old terminal receipts.

use super::*;

impl super::super::BrokerStore {
    pub(super) fn prune_terminal_guarded_exec_receipts(
        &mut self,
        session_id: i64,
    ) -> Result<(), BrokerError> {
        prune_terminal_guarded_exec_receipts(&self.conn, session_id)
    }
}

pub(super) fn prune_terminal_guarded_exec_receipts(
    connection: &rusqlite::Connection,
    session_id: i64,
) -> Result<(), BrokerError> {
    connection.execute(
        "DELETE FROM guarded_exec_receipts
         WHERE session_id = ?1
           AND receipt_id IN (
               SELECT receipt_id FROM guarded_exec_receipts
               WHERE session_id = ?1
                 AND (
                     phase IN ('not_started', 'completed')
                     OR (
                         phase = 'outcome_unknown'
                         AND process_group_cleanup = 'verified'
                     )
                 )
               ORDER BY created_at_ms DESC, receipt_id DESC
               LIMIT -1 OFFSET ?2
           )",
        params![session_id, RETAIN_TERMINAL_RECEIPTS_PER_SESSION],
    )?;
    Ok(())
}
