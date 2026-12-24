//! Verified merges and queue history.

use super::*;

impl BrokerStore {
    /// A session's `verified` queue rows, oldest first.
    pub(crate) fn verified_merge_queue_for_session(
        &self,
        session_id: i64,
    ) -> Result<Vec<MergeQueueEntry>, BrokerError> {
        let mut stmt = self.conn.prepare(&format!(
            "{MERGE_SELECT} WHERE session_id = ?1 AND status = 'verified' ORDER BY id ASC"
        ))?;
        let rows = stmt.query_map([session_id], merge_from_row)?;
        rows.map(|row| row?).collect()
    }

    /// Make a `verified` entry `externally_landed`: its work reached the
    /// default branch outside promotion, by a merged pull request. Emits
    /// `merge.externally_landed` in the same transaction. Unlike a generic
    /// transition it keeps the verification candidate, and it changes nothing
    /// (returning false) once the entry is no longer `verified`.
    pub(crate) fn mark_verified_merge_externally_landed(
        &mut self,
        entry_id: i64,
        details_json: &str,
    ) -> Result<bool, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let session_id: Option<i64> = tx
            .query_row(
                "SELECT session_id FROM merge_queue WHERE id = ?1 AND status = 'verified'",
                [entry_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(session_id) = session_id else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE merge_queue
             SET status = 'externally_landed', details_json = ?2, updated_at = ?3
             WHERE id = ?1 AND status = 'verified'",
            params![entry_id, details_json, now],
        )?;
        insert_event(
            &tx,
            now,
            "merge.externally_landed",
            Some(session_id),
            Some(details_json),
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn terminal_merge_queue_counts(
        &self,
    ) -> Result<Vec<crate::MergeQueueStatusCount>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT status, COUNT(*) FROM merge_queue
             WHERE status IN ('promoted', 'externally_landed', 'rejected', 'superseded')
             GROUP BY status",
        )?;
        let rows = stmt.query_map([], |row| {
            let value: String = row.get(0)?;
            let status = MergeStatus::parse(&value).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?;
            Ok(crate::MergeQueueStatusCount {
                status,
                count: row.get::<_, i64>(1)?.max(0) as usize,
            })
        })?;
        let mut counts = rows.collect::<Result<Vec<_>, _>>()?;
        counts.sort_by_key(|item| match item.status {
            MergeStatus::Promoted => 0,
            MergeStatus::ExternallyLanded => 1,
            MergeStatus::Rejected => 2,
            MergeStatus::Superseded => 3,
            _ => 4,
        });
        Ok(counts)
    }

    pub fn merge_queue_history_page(
        &self,
        limit: u32,
        before_id: Option<i64>,
    ) -> Result<crate::MergeQueueHistoryPage, BrokerError> {
        const MAX_LIMIT: u32 = 200;
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(BrokerError::InvalidMergeQueueHistoryLimit {
                limit,
                maximum: MAX_LIMIT,
            });
        }
        let mut stmt = self.conn.prepare(&format!(
            "{MERGE_SELECT}
             WHERE status IN ('promoted', 'externally_landed', 'rejected', 'superseded')
               AND (?1 IS NULL OR id < ?1)
             ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = stmt.query_map(
            rusqlite::params![before_id, i64::from(limit) + 1],
            merge_from_row,
        )?;
        let mut entries = rows.map(|row| row?).collect::<Result<Vec<_>, _>>()?;
        let has_more = entries.len() > limit as usize;
        entries.truncate(limit as usize);
        let next_before_id = has_more
            .then(|| entries.last().map(|entry| entry.id))
            .flatten();
        Ok(crate::MergeQueueHistoryPage {
            schema_version: crate::MERGE_QUEUE_HISTORY_SCHEMA_VERSION,
            entries,
            terminal_counts: self.terminal_merge_queue_counts()?,
            next_before_id,
        })
    }
}
