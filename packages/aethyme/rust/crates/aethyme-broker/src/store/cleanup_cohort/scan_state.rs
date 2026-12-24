//! Scan progress, pending deltas and authority revisions.

use super::*;

impl BrokerStore {
    pub(crate) fn cleanup_cohort_scan_state(
        &self,
        namespace: &str,
    ) -> Result<Option<CleanupCohortScanState>, BrokerError> {
        let _span = crate::phase_telemetry::span("cleanup_cohort_state_read");
        let state = self
            .conn
            .query_row(
                "SELECT s.revision, s.generation, s.alias_refresh_generation,
                        s.progress_sequence,
                        s.high_water_session_id,
                        s.after_session_id, s.complete, s.progress_at_ms,
                        (SELECT revision FROM session_cleanup_revision WHERE id = 1),
                        (SELECT COALESCE(MAX(id), 0) FROM sessions),
                        (SELECT COUNT(*) FROM cleanup_cohort_dirty_sessions)
                 FROM cleanup_cohort_scans s WHERE s.namespace = ?1",
                [namespace],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, bool>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, i64>(10)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            scan_revision,
            generation,
            alias_refresh_generation,
            progress_sequence,
            high_water,
            after,
            stored_complete,
            progress_at_ms,
            revision,
            current_high_water,
            pending_dirty_rows,
        )) = state
        else {
            return Ok(None);
        };
        let unresolved_rows = self.conn.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND resolution_error IS NOT NULL",
            [namespace],
            |row| row.get(0),
        )?;
        Ok(Some(CleanupCohortScanState {
            revision: scan_revision,
            generation,
            alias_refresh_generation,
            progress_sequence,
            high_water_session_id: high_water,
            after_session_id: after,
            complete: stored_complete
                && scan_revision == revision
                && high_water == current_high_water
                && pending_dirty_rows == 0,
            progress_at_ms,
            unresolved_rows,
            pending_dirty_rows,
        }))
    }

    /// Read the pending delta in one snapshot. It never writes: explicit
    /// marker review must not advance or reset the discovery index.
    pub(crate) fn cleanup_cohort_pending_delta(
        &self,
        namespace: &str,
        cap: usize,
    ) -> Result<Option<CleanupCohortPendingDelta>, BrokerError> {
        // Deferred on purpose: writable broker connections begin
        // `transaction()` immediately, and this read-only snapshot must not
        // take the write lock.
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        let Some((high_water, after, stored_complete)) = tx
            .query_row(
                "SELECT high_water_session_id, after_session_id, complete
                 FROM cleanup_cohort_scans WHERE namespace = ?1",
                [namespace],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let unresolved_rows = tx.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND resolution_error IS NOT NULL",
            [namespace],
            |row| row.get(0),
        )?;
        let mut stmt = tx.prepare(
            "SELECT d.session_id, s.worktree_path, r.raw_path, r.canonical_path, r.git_dir
             FROM cleanup_cohort_dirty_sessions d
             LEFT JOIN sessions s ON s.id = d.session_id
             LEFT JOIN cleanup_cohort_scan_rows r
               ON r.namespace = ?1 AND r.session_id = d.session_id
             ORDER BY d.session_id LIMIT ?2",
        )?;
        let limit = i64::try_from(cap.saturating_add(1)).unwrap_or(i64::MAX);
        let mut rows = Vec::new();
        for row in stmt.query_map(params![namespace, limit], |row| {
            let raw: Option<String> = row.get(2)?;
            let canonical: Option<String> = row.get(3)?;
            Ok(CleanupCohortPendingRow {
                current_raw_path: row.get(1)?,
                indexed: raw.zip(canonical).map(|(raw, canonical)| {
                    (
                        raw,
                        canonical,
                        row.get::<_, Option<String>>(4).ok().flatten(),
                    )
                }),
            })
        })? {
            rows.push(row?);
        }
        drop(stmt);
        tx.finish()?;
        Ok(Some(CleanupCohortPendingDelta {
            lap_complete: stored_complete && after >= high_water,
            unresolved_rows,
            rows: (rows.len() <= cap).then_some(rows),
        }))
    }

    pub(crate) fn cleanup_witness_revision(&self) -> Result<i64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT witness_revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn cleanup_authority_revisions(&self) -> Result<(i64, i64), BrokerError> {
        Ok(self.conn.query_row(
            "SELECT revision, witness_revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }
}
