//! Mark cohort rows dirty.

use super::*;

impl BrokerStore {
    /// Invalidate cached filesystem resolution for selected session rows. The
    /// authority revision and dirty markers are updated together so the next
    /// scan resolves these rows before exposing a complete cohort again.
    pub(crate) fn mark_cleanup_cohort_rows_dirty(
        &mut self,
        namespace: &str,
        session_ids: &[i64],
    ) -> Result<usize, BrokerError> {
        self.mark_cleanup_cohort_rows_dirty_where(namespace, session_ids, true)
    }

    /// Queue indexed rows whose session row no longer exists, exactly as the
    /// session delete trigger would have: a dirty marker with no session
    /// makes the next dirty page remove the index row, its ancestors and its
    /// group membership. A discovery lap walks only existing sessions, so it
    /// would never remove such a row; without this it stays unresolved.
    pub(crate) fn mark_orphaned_cleanup_cohort_rows_dirty(
        &mut self,
        namespace: &str,
        session_ids: &[i64],
    ) -> Result<usize, BrokerError> {
        self.mark_cleanup_cohort_rows_dirty_where(namespace, session_ids, false)
    }

    /// Mark indexed rows dirty whose session row exists (`session_exists`)
    /// or is gone, and that are not dirty already.
    fn mark_cleanup_cohort_rows_dirty_where(
        &mut self,
        namespace: &str,
        session_ids: &[i64],
        session_exists: bool,
    ) -> Result<usize, BrokerError> {
        if session_ids.is_empty() {
            return Ok(0);
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = BTreeSet::new();
        for session_id in session_ids.iter().copied() {
            let eligible = tx.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM cleanup_cohort_scan_rows r
                     WHERE r.namespace = ?1 AND r.session_id = ?2
                 ) AND EXISTS(SELECT 1 FROM sessions s WHERE s.id = ?2) = ?3
                 AND NOT EXISTS(
                     SELECT 1 FROM cleanup_cohort_dirty_sessions d
                     WHERE d.session_id = ?2
                 )",
                params![namespace, session_id, session_exists],
                |row| row.get::<_, bool>(0),
            )?;
            if eligible {
                ids.insert(session_id);
            }
        }
        if ids.is_empty() {
            tx.commit()?;
            return Ok(0);
        }
        tx.execute(
            "UPDATE session_cleanup_revision SET revision = revision + 1 WHERE id = 1",
            [],
        )?;
        let revision: i64 = tx.query_row(
            "SELECT revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        for session_id in &ids {
            tx.execute(
                "INSERT OR REPLACE INTO cleanup_cohort_dirty_sessions(session_id, revision)
                 VALUES (?1, ?2)",
                params![session_id, revision],
            )?;
        }
        tx.commit()?;
        Ok(ids.len())
    }
}
