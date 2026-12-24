//! Read recorded broker events and verified trains.

use super::*;

impl BrokerStore {
    pub(crate) fn session_vcs_counts(&self, session_id: i64) -> Result<(i64, i64), BrokerError> {
        self.conn
            .query_row(
                "SELECT rebase_count, conflict_count FROM sessions WHERE id = ?1",
                [session_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(BrokerError::from)
    }

    pub(crate) fn verified_train_candidates(
        &self,
        max_size: usize,
    ) -> Result<Vec<VerifiedTrainSession>, BrokerError> {
        let mut statement = self.conn.prepare(
            "WITH latest AS (
                 SELECT session_id, MAX(id) AS entry_id
                 FROM merge_queue GROUP BY session_id
             )
             SELECT s.id, s.worktree_path, s.jj_change_id,
                    COALESCE(s.trace_id, 'session-' || s.id), q.head_commit
             FROM latest l
             JOIN merge_queue q ON q.id = l.entry_id
             JOIN sessions s ON s.id = q.session_id
             WHERE q.status = 'verified'
               AND s.status IN ('active', 'idle', 'stale')
               AND s.cleanup_state = 'open'
               AND s.jj_change_id IS NOT NULL
               AND NOT EXISTS (
                   SELECT 1 FROM broker_events published
                   WHERE published.session_id = s.id
                     AND published.stage = 'pr_push'
                     AND published.outcome = 'ok'
               )
               AND NOT EXISTS (
                   SELECT 1 FROM coordinated_operations publication
                   WHERE publication.provider = 'git'
                     AND publication.authorization_reason =
                         ('publish verified integration train ' || s.train_id)
                     AND publication.status IN (
                         'prepared', 'running', 'succeeded',
                         'outcome_unknown', 'reconciled_succeeded'
                     )
               )
             ORDER BY q.id
             LIMIT ?1",
        )?;
        let rows = statement.query_map([i64::try_from(max_size).unwrap_or(i64::MAX)], |row| {
            Ok(VerifiedTrainSession {
                session_id: row.get(0)?,
                worktree_path: row.get(1)?,
                jj_change_id: row.get(2)?,
                trace_id: row.get(3)?,
                verified_head: row.get(4)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }

    /// Events whose timestamp is at or after since_utc, in durable ID order.
    pub(crate) fn broker_events_since(
        &self,
        since_utc: &str,
    ) -> Result<Vec<BrokerEvent>, BrokerError> {
        let mut statement = self.conn.prepare(
            "SELECT event_id, ts_utc, trace_id, session_id, train_id, jj_change_id,
                    stage, outcome, duration_ms, base_target_sha, head_commit_sha,
                    files_touched_count, conflicted_files_json, metadata_json
             FROM broker_events
             WHERE ts_utc >= ?1
             ORDER BY event_id",
        )?;
        let rows = statement.query_map([since_utc], broker_event_from_row)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(BrokerError::from)
    }

    pub(crate) fn unresolved_conflict(
        &self,
        session_id: i64,
    ) -> Result<Option<(i64, Vec<String>)>, BrokerError> {
        let latest_resolved: Option<i64> = self
            .conn
            .query_row(
                "SELECT event_id FROM broker_events
                 WHERE session_id = ?1 AND stage = 'conflict_resolved'
                 ORDER BY event_id DESC LIMIT 1",
                [session_id],
                |row| row.get(0),
            )
            .optional()?;
        let mut statement = self.conn.prepare(
            "SELECT ts_utc, conflicted_files_json FROM (
                 SELECT event_id, ts_utc, conflicted_files_json FROM broker_events
                 WHERE session_id = ?1 AND stage = 'conflict_detected'
                   AND event_id > COALESCE(?2, 0)
                 UNION ALL
                 SELECT event_id, ts_utc, conflicted_files_json FROM broker_events
                 WHERE session_id = ?1 AND stage = 'train_bisect'
                   AND json_extract(metadata_json, '$.reason') = 'jj_conflict'
                   AND event_id > COALESCE(?2, 0)
             ) ORDER BY event_id",
        )?;
        let rows = statement
            .query_map(params![session_id, latest_resolved], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let Some((started_at, _)) = rows.first() else {
            return Ok(None);
        };
        let Some(started_at) = crate::audit::parse_utc_ms(started_at) else {
            return Ok(None);
        };
        let mut paths = std::collections::BTreeSet::new();
        for (_, files_json) in rows {
            let files = serde_json::from_str::<Vec<String>>(&files_json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?;
            paths.extend(files);
        }
        Ok(Some((started_at, paths.into_iter().collect())))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedTrainSession {
    pub session_id: i64,
    pub worktree_path: String,
    pub jj_change_id: String,
    pub trace_id: String,
    pub verified_head: String,
}
