//! Read and persist one cohort scan page.

use super::*;

impl BrokerStore {
    /// Start or resume one bounded page of the session-path inventory. The
    /// revision and page are read in one write transaction, so the returned
    /// rows share the generation stored in the checkpoint.
    pub(crate) fn cleanup_cohort_scan_page(
        &mut self,
        namespace: &str,
        page_size: usize,
        now_ms: i64,
    ) -> Result<CleanupCohortScanPage, BrokerError> {
        let tx = {
            let _span = crate::phase_telemetry::span("cleanup_cohort_page_begin");
            self.conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?
        };
        let revision: i64 = tx.query_row(
            "SELECT revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let current_high_water: i64 =
            tx.query_row("SELECT COALESCE(MAX(id), 0) FROM sessions", [], |row| {
                row.get(0)
            })?;
        let dirty_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_dirty_sessions",
            [],
            |row| row.get(0),
        )?;
        let prior = tx
            .query_row(
                "SELECT revision, generation, alias_refresh_generation, progress_sequence,
                        high_water_session_id, after_session_id, complete, progress_at_ms
                 FROM cleanup_cohort_scans WHERE namespace = ?1",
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
                    ))
                },
            )
            .optional()?;
        let (
            scan_revision,
            generation,
            alias_refresh_generation,
            mut progress_sequence,
            high_water,
            mut after_session_id,
            mut stored_complete,
            mut progress_at_ms,
        ) = match prior {
            Some((
                scan_revision,
                generation,
                alias_refresh_generation,
                progress_sequence,
                old_high_water,
                after,
                complete,
                progress_at_ms,
            )) if (scan_revision == revision && old_high_water == current_high_water)
                || dirty_count > 0 =>
            {
                let high_water = old_high_water.max(current_high_water);
                if high_water != old_high_water {
                    tx.execute(
                        "UPDATE cleanup_cohort_scans
                             SET high_water_session_id = ?2
                             WHERE namespace = ?1",
                        params![namespace, high_water],
                    )?;
                }
                (
                    scan_revision,
                    generation,
                    alias_refresh_generation,
                    progress_sequence,
                    high_water,
                    after,
                    complete,
                    progress_at_ms,
                )
            }
            Some((_, generation, alias_generation, progress_sequence, _, _, _, progress_at_ms)) => {
                tx.execute(
                    "DELETE FROM cleanup_cohort_scans WHERE namespace = ?1",
                    [namespace],
                )?;
                let generation = generation.saturating_add(1).max(1);
                let alias_refresh_generation = alias_generation.saturating_add(1).max(1);
                let complete = current_high_water == 0 && dirty_count == 0;
                tx.execute(
                    "INSERT INTO cleanup_cohort_scans (
                             namespace, revision, generation, alias_refresh_generation,
                             progress_sequence, high_water_session_id, after_session_id,
                             complete, progress_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8)",
                    params![
                        namespace,
                        revision,
                        generation,
                        alias_refresh_generation,
                        progress_sequence,
                        current_high_water,
                        complete,
                        progress_at_ms
                    ],
                )?;
                (
                    revision,
                    generation,
                    alias_refresh_generation,
                    progress_sequence,
                    current_high_water,
                    0,
                    complete,
                    progress_at_ms,
                )
            }
            None => {
                let generation = 1;
                let alias_refresh_generation = 1;
                let progress_sequence = 0;
                let complete = current_high_water == 0 && dirty_count == 0;
                tx.execute(
                    "INSERT INTO cleanup_cohort_scans (
                             namespace, revision, generation, alias_refresh_generation,
                             high_water_session_id, after_session_id, complete, progress_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
                    params![
                        namespace,
                        revision,
                        generation,
                        alias_refresh_generation,
                        current_high_water,
                        complete,
                        now_ms
                    ],
                )?;
                (
                    revision,
                    generation,
                    alias_refresh_generation,
                    progress_sequence,
                    current_high_water,
                    0,
                    complete,
                    now_ms,
                )
            }
        };

        let mut dirty_sessions = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT session_id, revision FROM cleanup_cohort_dirty_sessions
                 ORDER BY session_id LIMIT ?1",
            )?;
            let rows = stmt.query_map([page_size.clamp(1, 32) as i64], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (session_id, dirty_revision) = row?;
                let query = format!("{} WHERE id = ?1", SESSION_SELECT);
                let session: Option<Session> = tx
                    .query_row(&query, [session_id], session_from_row)
                    .optional()?
                    .transpose()?;
                dirty_sessions.push(CleanupCohortDirtySession {
                    session_id,
                    revision: dirty_revision,
                    session,
                });
            }
        }

        let mut sessions = Vec::new();
        if dirty_sessions.is_empty() && !stored_complete {
            let mut stmt = tx.prepare(&format!(
                "{} WHERE id > ?1 AND id <= ?2 ORDER BY id LIMIT ?3",
                SESSION_SELECT
            ))?;
            let rows = stmt.query_map(
                params![after_session_id, high_water, page_size.clamp(1, 32) as i64],
                session_from_row,
            )?;
            for row in rows {
                sessions.push(row??);
            }
            if sessions.is_empty() {
                // Deleted IDs can leave gaps in the bounded range. With no
                // dirty rows left, an empty page proves there is no remaining
                // session row to index.
                after_session_id = high_water;
                stored_complete = true;
                progress_at_ms = now_ms;
                progress_sequence = progress_sequence.saturating_add(1);
                tx.execute(
                    "UPDATE cleanup_cohort_scans SET revision = ?2,
                         after_session_id = ?3, complete = 1, progress_at_ms = ?4,
                         progress_sequence = progress_sequence + 1
                     WHERE namespace = ?1",
                    params![namespace, revision, after_session_id, now_ms],
                )?;
            }
        }
        let unresolved_rows: i64 = tx.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND resolution_error IS NOT NULL",
            [namespace],
            |row| row.get(0),
        )?;
        {
            let _span = crate::phase_telemetry::span("cleanup_cohort_page_commit");
            tx.commit()?;
        }

        let pending_dirty_rows = dirty_count;
        let complete = stored_complete
            && dirty_sessions.is_empty()
            && scan_revision == revision
            && high_water == current_high_water;

        Ok(CleanupCohortScanPage {
            state: CleanupCohortScanState {
                revision,
                generation,
                alias_refresh_generation,
                progress_sequence,
                high_water_session_id: high_water,
                after_session_id,
                complete,
                progress_at_ms,
                unresolved_rows,
                pending_dirty_rows,
            },
            sessions,
            dirty_sessions,
        })
    }

    /// Commit one resolved page only if it still belongs to the current
    /// authority revision and checkpoint cursor. A mismatch never exposes a
    /// partial index; the next page call resets to the current generation.
    // The revision, alias generation, cursor and page remain explicit CAS inputs.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn persist_cleanup_cohort_scan_page(
        &mut self,
        namespace: &str,
        revision: i64,
        generation: i64,
        alias_refresh_generation: i64,
        expected_after: i64,
        rows: &[CleanupCohortResolvedRow],
        complete: bool,
        now_ms: i64,
    ) -> Result<CleanupCohortPersistOutcome, BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_revision: i64 = tx.query_row(
            "SELECT revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let current = tx
            .query_row(
                "SELECT revision, generation, alias_refresh_generation, high_water_session_id,
                        after_session_id, complete
                 FROM cleanup_cohort_scans WHERE namespace = ?1",
                [namespace],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            scan_revision,
            scan_generation,
            current_alias_refresh_generation,
            high_water,
            after,
            already_complete,
        )) = current
        else {
            tx.commit()?;
            return Ok(CleanupCohortPersistOutcome::Changed);
        };
        if scan_revision != revision
            || scan_generation != generation
            || current_alias_refresh_generation != alias_refresh_generation
            || after != expected_after
            || already_complete
        {
            tx.commit()?;
            return Ok(CleanupCohortPersistOutcome::Changed);
        }

        let mut previous = expected_after;
        let mut writes = Vec::with_capacity(rows.len());
        for row in rows {
            if row.session_id <= previous || row.session_id > high_water {
                return Err(BrokerError::InvalidSchemaMetadata(
                    "cleanup cohort page session ids are not ordered within its high-water mark"
                        .into(),
                ));
            }
            previous = row.session_id;
            writes.push(replace_cleanup_cohort_row(&tx, namespace, row)?);
        }
        let new_after = rows.last().map_or(high_water, |row| row.session_id);
        if complete && new_after < high_water {
            return Err(BrokerError::InvalidSchemaMetadata(
                "cleanup cohort scan cannot complete before its high-water mark".into(),
            ));
        }
        let pending_dirty_rows: i64 = tx.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_dirty_sessions",
            [],
            |row| row.get(0),
        )?;
        let current_high_water: i64 =
            tx.query_row("SELECT COALESCE(MAX(id), 0) FROM sessions", [], |row| {
                row.get(0)
            })?;
        let complete = complete && pending_dirty_rows == 0 && current_revision == revision;
        tx.execute(
            "UPDATE cleanup_cohort_scans
             SET after_session_id = ?2, high_water_session_id = ?3,
                 complete = ?4, progress_at_ms = ?5,
                 progress_sequence = progress_sequence + 1
             WHERE namespace = ?1 AND generation = ?6
               AND alias_refresh_generation = ?7 AND after_session_id = ?8",
            params![
                namespace,
                new_after,
                high_water.max(current_high_water),
                complete,
                now_ms,
                generation,
                alias_refresh_generation,
                expected_after
            ],
        )?;
        tx.commit()?;
        record_cleanup_cohort_page_writes(&writes);
        Ok(CleanupCohortPersistOutcome::Stored)
    }
}
