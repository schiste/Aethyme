//! Refresh the cohort index after alias changes.

use super::*;

impl BrokerStore {
    /// Begin one fresh pass over every registered session path. An unfinished
    /// lap resumes across worker invocations; a completed lap is rewound only
    /// when a new cleanup pass explicitly asks for fresh filesystem coverage.
    pub(crate) fn begin_cleanup_cohort_alias_refresh(
        &mut self,
        namespace: &str,
        now_ms: i64,
    ) -> Result<CleanupCohortScanState, BrokerError> {
        self.start_cleanup_cohort_alias_refresh(namespace, now_ms, true)
    }

    /// [`Self::begin_cleanup_cohort_alias_refresh`] that never starts a new
    /// lap: a stored lap that is complete with no dirty row is left exactly
    /// as it is. A walker that chose to drain dirty rows or finish a lap
    /// from state it read earlier uses this, so a lap another walker
    /// completed meanwhile is not rewound under it.
    pub(crate) fn resume_cleanup_cohort_alias_refresh(
        &mut self,
        namespace: &str,
        now_ms: i64,
    ) -> Result<CleanupCohortScanState, BrokerError> {
        self.start_cleanup_cohort_alias_refresh(namespace, now_ms, false)
    }

    fn start_cleanup_cohort_alias_refresh(
        &mut self,
        namespace: &str,
        now_ms: i64,
        may_rewind: bool,
    ) -> Result<CleanupCohortScanState, BrokerError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let revision: i64 = tx.query_row(
            "SELECT revision FROM session_cleanup_revision WHERE id = 1",
            [],
            |row| row.get(0),
        )?;
        let high_water: i64 =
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
                "SELECT revision, generation, alias_refresh_generation,
                        progress_sequence, high_water_session_id, after_session_id,
                        complete, progress_at_ms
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
        let rewound =
            may_rewind && matches!(prior, Some((.., complete, _)) if complete && dirty_count == 0);
        let state = match prior {
            Some((
                scan_revision,
                generation,
                alias_generation,
                progress_sequence,
                old_high_water,
                after,
                complete,
                progress,
            )) if !complete || dirty_count > 0 => {
                let effective_high_water = old_high_water.max(high_water);
                if effective_high_water != old_high_water {
                    tx.execute(
                        "UPDATE cleanup_cohort_scans SET high_water_session_id = ?2
                             WHERE namespace = ?1",
                        params![namespace, effective_high_water],
                    )?;
                }
                CleanupCohortScanState {
                    revision: scan_revision,
                    generation,
                    alias_refresh_generation: alias_generation,
                    progress_sequence,
                    high_water_session_id: effective_high_water,
                    after_session_id: after,
                    complete: false,
                    progress_at_ms: progress,
                    unresolved_rows: 0,
                    pending_dirty_rows: dirty_count,
                }
            }
            Some((
                scan_revision,
                generation,
                alias_generation,
                progress_sequence,
                old_high_water,
                after,
                _,
                progress_at_ms,
            )) if !may_rewind => CleanupCohortScanState {
                revision: scan_revision,
                generation,
                alias_refresh_generation: alias_generation,
                progress_sequence,
                high_water_session_id: old_high_water,
                after_session_id: after,
                complete: true,
                progress_at_ms,
                unresolved_rows: 0,
                pending_dirty_rows: 0,
            },
            Some((_, generation, alias_generation, progress_sequence, _, _, _, progress_at_ms)) => {
                let next_alias_generation = alias_generation.saturating_add(1).max(1);
                let complete = high_water == 0 && dirty_count == 0;
                tx.execute(
                    "UPDATE cleanup_cohort_scans SET revision = ?2,
                         alias_refresh_generation = ?3,
                         high_water_session_id = ?4, after_session_id = 0,
                         complete = ?5
                     WHERE namespace = ?1",
                    params![
                        namespace,
                        revision,
                        next_alias_generation,
                        high_water,
                        complete
                    ],
                )?;
                CleanupCohortScanState {
                    revision,
                    generation,
                    alias_refresh_generation: next_alias_generation,
                    progress_sequence,
                    high_water_session_id: high_water,
                    after_session_id: 0,
                    complete,
                    progress_at_ms,
                    unresolved_rows: 0,
                    pending_dirty_rows: dirty_count,
                }
            }
            None => {
                let complete = high_water == 0 && dirty_count == 0;
                tx.execute(
                    "INSERT INTO cleanup_cohort_scans (
                         namespace, revision, generation, alias_refresh_generation,
                         high_water_session_id, after_session_id, complete, progress_at_ms
                     ) VALUES (?1, ?2, 1, 1, ?3, 0, ?4, ?5)",
                    params![namespace, revision, high_water, complete, now_ms],
                )?;
                CleanupCohortScanState {
                    revision,
                    generation: 1,
                    alias_refresh_generation: 1,
                    progress_sequence: 0,
                    high_water_session_id: high_water,
                    after_session_id: 0,
                    complete,
                    progress_at_ms: now_ms,
                    unresolved_rows: 0,
                    pending_dirty_rows: dirty_count,
                }
            }
        };
        let unresolved_rows: i64 = tx.query_row(
            "SELECT COUNT(*) FROM cleanup_cohort_scan_rows
             WHERE namespace = ?1 AND resolution_error IS NOT NULL",
            [namespace],
            |row| row.get(0),
        )?;
        tx.commit()?;
        if rewound {
            crate::phase_telemetry::add(
                "cleanup_cohort_alias_lap_rewound",
                std::time::Duration::ZERO,
            );
        }
        Ok(CleanupCohortScanState {
            unresolved_rows,
            ..state
        })
    }

    /// Up to `limit` indexed rows after `after_session_id` whose path
    /// resolution failed, in session order, each with whether its session
    /// row still exists. Marking a live one dirty re-resolves only that row;
    /// see [`Self::mark_orphaned_cleanup_cohort_rows_dirty`] for the others.
    pub(crate) fn cleanup_cohort_unresolved_rows(
        &self,
        namespace: &str,
        after_session_id: i64,
        limit: usize,
    ) -> Result<Vec<(i64, bool)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT r.session_id, EXISTS(SELECT 1 FROM sessions s WHERE s.id = r.session_id)
             FROM cleanup_cohort_scan_rows r
             WHERE r.namespace = ?1 AND r.resolution_error IS NOT NULL
               AND r.session_id > ?3
             ORDER BY r.session_id LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![
                namespace,
                i64::try_from(limit).unwrap_or(i64::MAX),
                after_session_id
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
        )?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }
}
