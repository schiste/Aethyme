//! Read merge queue entries.

use super::*;

impl BrokerStore {
    pub fn merge_queue(&self) -> Result<Vec<MergeQueueEntry>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!("{MERGE_SELECT} ORDER BY id"))?;
        let rows = stmt.query_map([], merge_from_row)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row??);
        }
        Ok(entries)
    }

    /// One exact merge queue entry for read-only projections.
    pub fn merge_queue_entry(&self, entry_id: i64) -> Result<MergeQueueEntry, BrokerError> {
        self.conn
            .query_row(
                &format!("{MERGE_SELECT} WHERE id = ?1"),
                [entry_id],
                merge_from_row,
            )
            .optional()?
            .ok_or(BrokerError::SessionNotFound(entry_id))?
    }

    /// Read one queue row when present, preserving typed decode errors.
    ///
    /// Cleanup provenance already knows the accepted entry id; decoding the
    /// entire queue to find it makes an unrelated malformed historical row
    /// block finishing this session.
    pub(crate) fn merge_queue_entry_if_exists(
        &self,
        entry_id: i64,
    ) -> Result<Option<MergeQueueEntry>, BrokerError> {
        self.conn
            .query_row(
                &format!("{MERGE_SELECT} WHERE id = ?1"),
                [entry_id],
                merge_from_row,
            )
            .optional()?
            .transpose()
    }

    pub fn current_merge_queue(&self) -> Result<Vec<MergeQueueEntry>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{MERGE_SELECT}
             WHERE status IN ('submitted', 'simulating', 'conflict', 'verified')
             ORDER BY id"
        ))?;
        let rows = stmt.query_map([], merge_from_row)?;
        rows.map(|row| row?).collect()
    }
}
