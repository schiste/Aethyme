//! Persist the rows of a dirty cohort page.

use super::*;

impl BrokerStore {
    pub(crate) fn persist_cleanup_cohort_dirty_page(
        &mut self,
        namespace: &str,
        generation: i64,
        alias_refresh_generation: i64,
        items: &[CleanupCohortDirtyResolvedRow],
        now_ms: i64,
    ) -> Result<CleanupCohortPersistOutcome, BrokerError> {
        let tx = {
            let _span = crate::phase_telemetry::span("cleanup_cohort_dirty_begin");
            self.conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?
        };
        let scan = tx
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
            old_high_water,
            old_after,
            was_complete,
        )) = scan
        else {
            tx.commit()?;
            return Ok(CleanupCohortPersistOutcome::Changed);
        };
        if scan_generation != generation
            || current_alias_refresh_generation != alias_refresh_generation
        {
            tx.commit()?;
            return Ok(CleanupCohortPersistOutcome::Changed);
        }

        let mut removed_paths = BTreeSet::<String>::new();
        let mut writes = Vec::new();
        let mut applied_items = 0i64;
        for item in items {
            let current_dirty_revision = tx
                .query_row(
                    "SELECT revision FROM cleanup_cohort_dirty_sessions
                     WHERE session_id = ?1",
                    [item.session_id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?;
            if current_dirty_revision != Some(item.revision) {
                continue;
            }
            applied_items += 1;
            if item
                .row
                .as_ref()
                .is_some_and(|row| row.session_id != item.session_id)
            {
                return Err(BrokerError::InvalidSchemaMetadata(
                    "dirty cleanup cohort row has a mismatched session id".into(),
                ));
            }
            // A row that still resolves to what is stored writes nothing; a
            // changed one writes only its differences, as a discovery page
            // does. A session that is gone loses its row and ancestors.
            match &item.row {
                Some(row) => writes.push(replace_cleanup_cohort_row(&tx, namespace, row)?),
                None => {
                    if let Some(old_path) =
                        remove_cleanup_cohort_row(&tx, namespace, item.session_id)?
                    {
                        removed_paths.insert(old_path);
                    }
                }
            }
            tx.execute(
                "DELETE FROM cleanup_cohort_dirty_sessions
                 WHERE session_id = ?1 AND revision = ?2",
                params![item.session_id, item.revision],
            )?;
        }
        sync_cleanup_cohort_groups(&tx, namespace, &removed_paths)?;

        let current_revision: i64 = tx.query_row(
            "SELECT revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let current_high_water: i64 =
            tx.query_row("SELECT COALESCE(MAX(id), 0) FROM sessions", [], |row| {
                row.get(0)
            })?;
        let pending_dirty_rows: i64 = tx.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_dirty_sessions",
            [],
            |row| row.get(0),
        )?;
        let can_complete = pending_dirty_rows == 0 && (was_complete || old_after >= old_high_water);
        let (after_session_id, high_water, complete, revision) = if pending_dirty_rows == 0 {
            if can_complete {
                (
                    current_high_water,
                    current_high_water,
                    true,
                    current_revision,
                )
            } else {
                (
                    old_after,
                    old_high_water.max(current_high_water),
                    false,
                    current_revision,
                )
            }
        } else {
            (
                old_after,
                old_high_water.max(current_high_water),
                false,
                scan_revision,
            )
        };
        tx.execute(
            "UPDATE cleanup_cohort_scans
             SET revision = ?2, high_water_session_id = ?3,
                 after_session_id = ?4, complete = ?5,
                 progress_at_ms = CASE WHEN ?9 > 0 THEN ?6 ELSE progress_at_ms END,
                 progress_sequence = progress_sequence + (?9 > 0)
             WHERE namespace = ?1 AND generation = ?7
               AND alias_refresh_generation = ?8",
            params![
                namespace,
                revision,
                high_water,
                after_session_id,
                complete,
                now_ms,
                generation,
                alias_refresh_generation,
                applied_items
            ],
        )?;
        {
            let _span = crate::phase_telemetry::span("cleanup_cohort_dirty_commit");
            tx.commit()?;
        }
        crate::phase_telemetry::add(
            "cleanup_cohort_dirty_page_commits",
            std::time::Duration::ZERO,
        );
        for _ in 0..applied_items {
            crate::phase_telemetry::add(
                "cleanup_cohort_dirty_rows_applied",
                std::time::Duration::ZERO,
            );
        }
        for _ in &removed_paths {
            crate::phase_telemetry::add(
                "cleanup_cohort_dirty_rows_removed",
                std::time::Duration::ZERO,
            );
        }
        record_cleanup_cohort_row_writes(&writes);
        Ok(CleanupCohortPersistOutcome::Stored)
    }
}
