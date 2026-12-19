use super::*;

use crate::audit::{
    BrokerEvent, BrokerOutcome, BrokerStage, NewBrokerEvent, format_utc_ms, utc_now_ms,
};
use serde_json::Value;

static NEXT_TRACE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl BrokerStore {
    /// Insert one immutable audit row and flush its durable mirror outbox.
    pub fn record_broker_event(
        &mut self,
        repository_root: &Path,
        mut event: NewBrokerEvent,
    ) -> Result<BrokerEvent, BrokerError> {
        if let Some(metadata) = event.metadata.as_object_mut() {
            metadata.insert(
                "aethyme_version".into(),
                Value::from(env!("CARGO_PKG_VERSION")),
            );
        }
        let now = utc_now_ms();
        let session_identity = match event.session_id {
            Some(session_id) => self
                .conn
                .query_row(
                    "SELECT COALESCE(trace_id, 'session-' || id), jj_change_id FROM sessions WHERE id = ?1",
                    [session_id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
                )
                .optional()?,
            None => None,
        };
        let (stored_trace_id, stored_change_id) = session_identity.unzip();
        let trace_id = match (event.trace_id, event.session_id) {
            (Some(trace_id), _) => trace_id,
            (None, Some(session_id)) => {
                stored_trace_id.unwrap_or_else(|| format!("session-{session_id}"))
            }
            (None, None) => event
                .train_id
                .as_ref()
                .map(|train_id| format!("train:{train_id}"))
                .unwrap_or_else(|| {
                    format!(
                        "trace:{now}:{:016x}",
                        NEXT_TRACE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    )
                }),
        };
        let ts_utc = format_utc_ms(now);
        let transaction = self.conn.transaction()?;
        if let Some(session_id) = event.session_id {
            if event.stage != BrokerStage::ConflictDetected
                && let Some(jj_change_id) = event.jj_change_id.as_deref()
            {
                transaction.execute(
                    "UPDATE sessions SET jj_change_id = ?1 WHERE id = ?2",
                    params![jj_change_id, session_id],
                )?;
            }
            if let Some(train_id) = event.train_id.as_deref() {
                transaction.execute(
                    "UPDATE sessions SET train_id = ?1 WHERE id = ?2",
                    params![train_id, session_id],
                )?;
            }
            if event.stage == BrokerStage::RebaseSync
                && event.metadata.get("rebased").and_then(Value::as_bool) == Some(true)
            {
                transaction.execute(
                    "UPDATE sessions SET rebase_count = rebase_count + 1 WHERE id = ?1",
                    [session_id],
                )?;
            }
            if event.stage == BrokerStage::ConflictDetected
                || (event.stage == BrokerStage::TrainBisect
                    && event.metadata.get("reason").and_then(Value::as_str) == Some("jj_conflict"))
            {
                transaction.execute(
                    "UPDATE sessions SET conflict_count = conflict_count + 1 WHERE id = ?1",
                    [session_id],
                )?;
            }
        }
        let jj_change_id = event.jj_change_id.or(stored_change_id.flatten());
        let conflicted_files_json = serde_json::to_string(&event.conflicted_files)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        let metadata_json = event.metadata.to_string();
        transaction.execute(
            "INSERT INTO broker_events (
                 ts_utc, trace_id, session_id, train_id, jj_change_id, stage, outcome,
                 duration_ms, base_target_sha, head_commit_sha, files_touched_count,
                 conflicted_files_json, metadata_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                ts_utc,
                trace_id,
                event.session_id,
                event.train_id,
                jj_change_id,
                event.stage.as_str(),
                event.outcome.as_str(),
                event.duration_ms.max(0),
                event.base_target_sha,
                event.head_commit_sha,
                event.files_touched_count.max(0),
                conflicted_files_json,
                metadata_json,
            ],
        )?;
        let event_id = transaction.last_insert_rowid();
        let recorded = BrokerEvent {
            event_id,
            ts_utc,
            trace_id,
            session_id: event.session_id,
            train_id: event.train_id,
            jj_change_id,
            stage: event.stage,
            outcome: event.outcome,
            duration_ms: event.duration_ms.max(0),
            base_target_sha: event.base_target_sha,
            head_commit_sha: event.head_commit_sha,
            files_touched_count: event.files_touched_count.max(0),
            conflicted_files_json: event.conflicted_files,
            metadata_json: event.metadata,
        };
        transaction.commit()?;
        self.flush_broker_event_sink(repository_root)?;
        Ok(recorded)
    }

    pub(crate) fn session_has_jj_workspace(&self, session_id: i64) -> Result<bool, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT jj_change_id IS NOT NULL FROM sessions WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )?)
    }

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

    /// Aggregate the VCS optimization contract from immutable event rows.
    pub(crate) fn broker_optimization_metrics(
        &self,
        repository_root: &Path,
        since_utc: &str,
        window_seconds: u64,
        report: Option<&mut crate::metric_window::Report>,
    ) -> Result<serde_json::Value, BrokerError> {
        let _span = crate::phase_telemetry::span("broker_optimization_metrics");
        use std::collections::{BTreeMap, BTreeSet};

        let events = match report {
            Some(report) => self.metric_audit(report)?,
            None => self.broker_events_since(since_utc)?,
        };
        let mut first_push = BTreeMap::<i64, i64>::new();
        let mut pr_groups = BTreeSet::new();
        let mut rebases_by_session = BTreeMap::<i64, u64>::new();
        let mut conflicted_sessions = BTreeSet::new();
        let mut rebased_sessions = BTreeSet::new();
        let mut rebase_attempt_sessions = BTreeSet::new();
        let mut hotspots = BTreeMap::<String, u64>::new();
        let mut gate_durations = Vec::new();
        let mut rebase_durations = Vec::new();
        let mut conflict_resolution_durations = Vec::new();
        let mut bisections = 0u64;

        for event in &events {
            let event_ms = crate::audit::parse_utc_ms(&event.ts_utc).unwrap_or_default();
            match event.stage {
                BrokerStage::WorkspaceCreate => {}
                BrokerStage::RebaseSync => {
                    rebase_durations.push(event.duration_ms);
                    if let Some(session_id) = event.session_id {
                        rebase_attempt_sessions.insert(session_id);
                        let rebased = event
                            .metadata_json
                            .get("rebased")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false);
                        let rebase_increment = event
                            .metadata_json
                            .get("rebase_increment")
                            .and_then(serde_json::Value::as_u64)
                            .unwrap_or(u64::from(rebased));
                        let rebase_count = rebases_by_session.entry(session_id).or_default();
                        *rebase_count += rebase_increment;
                        if rebase_increment > 0 {
                            rebased_sessions.insert(session_id);
                        }
                    }
                }
                BrokerStage::ConflictDetected => {
                    if let Some(session_id) = event.session_id {
                        conflicted_sessions.insert(session_id);
                    }
                    for path in &event.conflicted_files_json {
                        *hotspots.entry(path.clone()).or_default() += 1;
                    }
                }
                BrokerStage::ConflictResolved => {
                    conflict_resolution_durations.push(event.duration_ms);
                }
                BrokerStage::GateRun => gate_durations.push(event.duration_ms),
                BrokerStage::TrainBisect => {
                    bisections += 1;
                    if event.metadata_json.get("reason").and_then(Value::as_str)
                        == Some("jj_conflict")
                    {
                        for path in &event.conflicted_files_json {
                            *hotspots.entry(path.clone()).or_default() += 1;
                        }
                    }
                }
                BrokerStage::PrPush if event.outcome == BrokerOutcome::Ok => {
                    if let Some(session_id) = event.session_id {
                        first_push
                            .entry(session_id)
                            .and_modify(|first| *first = (*first).min(event_ms))
                            .or_insert(event_ms);
                    }
                    pr_groups.insert(event.train_id.clone().unwrap_or_else(|| {
                        event
                            .session_id
                            .map(|session_id| format!("session-{session_id}"))
                            .unwrap_or_else(|| format!("event-{}", event.event_id))
                    }));
                }
                BrokerStage::PrPush => {}
                BrokerStage::AgentExec | BrokerStage::TrainAssemble => {}
            }
        }

        let mut lead_times = Vec::new();
        for (session_id, pushed_at) in &first_push {
            let started_at: Option<i64> = self
                .conn
                .query_row(
                    "SELECT created_at FROM sessions WHERE id = ?1",
                    [session_id],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(started_at) = started_at {
                lead_times.push((pushed_at - started_at).max(0));
            }
        }
        let mut conflict_hotspots = hotspots.into_iter().collect::<Vec<_>>();
        conflict_hotspots.sort_by(|(left_path, left_count), (right_path, right_count)| {
            right_count
                .cmp(left_count)
                .then_with(|| left_path.cmp(right_path))
        });
        conflict_hotspots.truncate(10);

        let now_ms = crate::audit::utc_now_ms();
        let (starvation_rebases, starvation_age_hours) = metric_thresholds(repository_root);
        let mut statement = self.conn.prepare(
            "SELECT id, created_at, rebase_count, conflict_count, trace_id
             FROM sessions WHERE status IN ('active', 'idle', 'stale') ORDER BY id",
        )?;
        let active_sessions = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut starved = Vec::new();
        for (session_id, created_at, rebase_count, conflict_count, trace_id) in active_sessions {
            let age_ms = now_ms.saturating_sub(created_at).max(0);
            let age_hours = age_ms / 3_600_000;
            if rebase_count >= i64::from(starvation_rebases)
                || age_ms >= i64::from(starvation_age_hours) * 3_600_000
            {
                starved.push(serde_json::json!({
                    "session_id": session_id,
                    "trace_id": trace_id.unwrap_or_else(|| format!("session-{session_id}")),
                    "age_hours": age_hours,
                    "rebase_count": rebase_count,
                    "conflict_count": conflict_count,
                }));
            }
        }

        Ok(serde_json::json!({
            "schema": "aethyme.broker.optimization-metrics/v1",
            "window_seconds": window_seconds,
            "throughput": {
                "sessions_completed": first_push.len(),
                "sessions_pushed": first_push.len(),
                "consolidated_prs_pushed": pr_groups.len(),
                "compression_ratio": if pr_groups.is_empty() { 0.0 } else { first_push.len() as f64 / pr_groups.len() as f64 },
                "sessions_per_hour": if window_seconds == 0 { 0.0 } else { first_push.len() as f64 * 3600.0 / window_seconds as f64 },
            },
            "latency_ms": {
                "session_lead_time": percentiles(lead_times),
                "gate_execution": percentiles(gate_durations),
                "rebase_sync": percentiles(rebase_durations),
                "conflict_resolution": percentiles(conflict_resolution_durations),
            },
            "conflicts": {
                "rebase_count_by_session": rebases_by_session,
                "sessions_with_rebase": rebased_sessions.len(),
                "sessions_with_conflict": conflicted_sessions.len(),
                "sessions_with_rebase_attempt": rebase_attempt_sessions.len(),
                "conflict_rate": if rebase_attempt_sessions.is_empty() { 0.0 } else { conflicted_sessions.len() as f64 / rebase_attempt_sessions.len() as f64 },
                "conflict_rate_pct": if rebase_attempt_sessions.is_empty() { 0.0 } else { conflicted_sessions.len() as f64 * 100.0 / rebase_attempt_sessions.len() as f64 },
                "conflict_hotspots": conflict_hotspots.into_iter().map(|(path, count)| serde_json::json!({"path": path, "count": count})).collect::<Vec<_>>(),
                "train_bisections": bisections,
            },
            "starvation": {
                "thresholds": {"rebase_count": starvation_rebases, "age_hours": starvation_age_hours},
                "count": starved.len(),
                "sessions": starved,
            },
        }))
    }

    pub(super) fn flush_broker_event_sink(
        &mut self,
        repository_root: &Path,
    ) -> Result<(), BrokerError> {
        let _span = crate::phase_telemetry::span("broker_event_sink_flush");
        let pending = {
            let mut statement = self.conn.prepare(
                "SELECT event_id, payload_json FROM broker_event_sink_outbox ORDER BY event_id",
            )?;
            statement
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (event_id, payload_json) in pending {
            let event: BrokerEvent = serde_json::from_str(&payload_json).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(error),
                )
            })?;
            crate::audit::append_jsonl_event(repository_root, &event).map_err(|source| {
                BrokerError::Io {
                    path: repository_root.join(".aethyme/telemetry/events.jsonl"),
                    source,
                }
            })?;
            self.conn.execute(
                "DELETE FROM broker_event_sink_outbox WHERE event_id = ?1",
                [event_id],
            )?;
        }
        Ok(())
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

fn percentiles(mut values: Vec<i64>) -> serde_json::Value {
    values.retain(|value| *value >= 0);
    values.sort_unstable();
    let percentile = |numerator: usize, denominator: usize| -> Option<i64> {
        if values.is_empty() {
            return None;
        }
        let rank = values.len().saturating_mul(numerator).div_ceil(denominator);
        values.get(rank.saturating_sub(1)).copied()
    };
    serde_json::json!({
        "sample_count": values.len(),
        "p50": percentile(50, 100),
        "p95": percentile(95, 100),
        "p99": percentile(99, 100),
    })
}

fn metric_thresholds(repository_root: &Path) -> (u32, u32) {
    let config =
        crate::config_source::read_config_toml(&repository_root.join(".aethyme"), "config")
            .ok()
            .flatten()
            .and_then(|(_, text)| text.parse::<toml::Value>().ok());
    let value = |key: &str, default: u32| {
        config
            .as_ref()
            .and_then(|value| value.get("metrics")?.get(key)?.as_integer())
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
            .unwrap_or(default)
    };
    (
        value("starvation_rebase_count", 5),
        value("starvation_age_hours", 24),
    )
}

pub(super) fn broker_event_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BrokerEvent> {
    let stage: String = row.get(6)?;
    let outcome: String = row.get(7)?;
    let files_json: String = row.get(12)?;
    let metadata_json: String = row.get(13)?;
    Ok(BrokerEvent {
        event_id: row.get(0)?,
        ts_utc: row.get(1)?,
        trace_id: row.get(2)?,
        session_id: row.get(3)?,
        train_id: row.get(4)?,
        jj_change_id: row.get(5)?,
        stage: parse_stage(&stage).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(format!(
                    "unknown broker event stage {stage:?}"
                ))),
            )
        })?,
        outcome: parse_outcome(&outcome).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                7,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(format!(
                    "unknown broker event outcome {outcome:?}"
                ))),
            )
        })?,
        duration_ms: row.get(8)?,
        base_target_sha: row.get(9)?,
        head_commit_sha: row.get(10)?,
        files_touched_count: row.get(11)?,
        conflicted_files_json: serde_json::from_str(&files_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                12,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
        metadata_json: serde_json::from_str(&metadata_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                13,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?,
    })
}

fn parse_stage(value: &str) -> Option<BrokerStage> {
    Some(match value {
        "workspace_create" => BrokerStage::WorkspaceCreate,
        "agent_exec" => BrokerStage::AgentExec,
        "rebase_sync" => BrokerStage::RebaseSync,
        "conflict_detected" => BrokerStage::ConflictDetected,
        "conflict_resolved" => BrokerStage::ConflictResolved,
        "gate_run" => BrokerStage::GateRun,
        "train_assemble" => BrokerStage::TrainAssemble,
        "train_bisect" => BrokerStage::TrainBisect,
        "pr_push" => BrokerStage::PrPush,
        _ => return None,
    })
}

fn parse_outcome(value: &str) -> Option<BrokerOutcome> {
    Some(match value {
        "ok" => BrokerOutcome::Ok,
        "conflict" => BrokerOutcome::Conflict,
        "gate_failed" => BrokerOutcome::GateFailed,
        "bisected" => BrokerOutcome::Bisected,
        "timeout" => BrokerOutcome::Timeout,
        "error" => BrokerOutcome::Error,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{BrokerStage, NewBrokerEvent};
    use serde_json::json;

    fn init_repository(root: &Path) {
        let output = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(root)
            .output()
            .unwrap();
        assert!(output.status.success());
    }

    #[test]
    fn verified_train_candidates_excludes_published_and_ambiguous_trains() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let now = utc_now_ms();
        for session_id in 1..=3 {
            store
                .conn
                .execute(
                    "INSERT INTO sessions (
                         id, worktree_path, branch, origin, status, created_at,
                         updated_at, last_activity_at, jj_change_id
                     ) VALUES (?1, ?2, ?3, 'spawned', 'active', ?4, ?4, ?4, ?5)",
                    params![
                        session_id,
                        format!("/repo/{session_id}"),
                        format!("agent/{session_id}"),
                        now,
                        format!("change-{session_id}"),
                    ],
                )
                .unwrap();
            store
                .conn
                .execute(
                    "INSERT INTO merge_queue (
                         session_id, head_commit, base_commit, status, created_at, updated_at
                     ) VALUES (?1, ?2, 'base', 'verified', ?3, ?3)",
                    params![session_id, format!("head-{session_id}"), now],
                )
                .unwrap();
        }

        let mut published = NewBrokerEvent::new(BrokerStage::PrPush, BrokerOutcome::Ok, 10);
        published.session_id = Some(1);
        published.train_id = Some("train-already-published".into());
        store
            .record_broker_event(repository.path(), published)
            .unwrap();

        let mut assembled = NewBrokerEvent::new(BrokerStage::TrainAssemble, BrokerOutcome::Ok, 10);
        assembled.session_id = Some(3);
        assembled.train_id = Some("train-interrupted".into());
        store
            .record_broker_event(repository.path(), assembled)
            .unwrap();
        let publication = store
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id: 3,
                provider: OperationProvider::Git,
                repository: "fixture/project".into(),
                scope: "repository".into(),
                effect: OperationEffect::Write,
                authorization_reason: Some(
                    "publish verified integration train train-interrupted".into(),
                ),
                command_json: r#"["push","origin","head:refs/heads/agent/train-interrupted"]"#
                    .into(),
                pid: i64::from(std::process::id()),
                host_operation_id: None,
                identity_provenance: OperationIdentityProvenance::LocalRepository,
            })
            .unwrap();

        let eligible = |store: &BrokerStore| {
            store
                .verified_train_candidates(8)
                .unwrap()
                .into_iter()
                .map(|candidate| candidate.session_id)
                .collect::<Vec<_>>()
        };
        for status in [
            "prepared",
            "running",
            "outcome_unknown",
            "succeeded",
            "reconciled_succeeded",
        ] {
            store
                .conn
                .execute(
                    "UPDATE coordinated_operations SET status = ?1 WHERE id = ?2",
                    params![status, publication.id],
                )
                .unwrap();
            assert_eq!(eligible(&store), [2], "{status}");
        }
        for status in ["failed", "reconciled_failed"] {
            store
                .conn
                .execute(
                    "UPDATE coordinated_operations SET status = ?1 WHERE id = ?2",
                    params![status, publication.id],
                )
                .unwrap();
            assert_eq!(eligible(&store), [2, 3], "{status}");
        }
    }

    #[test]
    fn broker_event_insert_is_immutable_and_mirrored_to_jsonl() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let mut event =
            NewBrokerEvent::new(BrokerStage::ConflictDetected, BrokerOutcome::Conflict, 12);
        event.trace_id = Some("trace-test".into());
        event.conflicted_files = vec!["src/lib.rs".into(), "Cargo.toml".into()];
        event.metadata = json!({"rebase_count": 3});
        let recorded = store.record_broker_event(repository.path(), event).unwrap();

        assert_eq!(recorded.trace_id, "trace-test");
        assert_eq!(recorded.duration_ms, 12);
        assert_eq!(
            recorded.conflicted_files_json,
            vec!["src/lib.rs".to_string(), "Cargo.toml".to_string()]
        );
        let text =
            std::fs::read_to_string(repository.path().join(".aethyme/telemetry/events.jsonl"))
                .unwrap();
        let mirrored: BrokerEvent = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(mirrored.event_id, recorded.event_id);
        assert_eq!(mirrored.trace_id, "trace-test");

        let update = store.conn.execute(
            "UPDATE broker_events SET outcome = 'ok' WHERE event_id = ?1",
            [recorded.event_id],
        );
        assert!(update.is_err());
    }

    #[test]
    fn opening_the_store_retries_events_waiting_in_the_jsonl_outbox() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let ts_utc = format_utc_ms(utc_now_ms());
        let event_id = store
            .conn
            .query_row(
                "INSERT INTO broker_events (
                     ts_utc, trace_id, stage, outcome, duration_ms,
                     conflicted_files_json, metadata_json
                 ) VALUES (?1, 'trace-retry', 'workspace_create', 'ok', 17, '[]', '{}')
                 RETURNING event_id",
                [ts_utc],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        drop(store);

        let reopened = BrokerStore::open_in_repo(repository.path()).unwrap();
        let text =
            std::fs::read_to_string(repository.path().join(".aethyme/telemetry/events.jsonl"))
                .unwrap();
        let mirrored: BrokerEvent = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(mirrored.event_id, event_id);
        assert_eq!(mirrored.trace_id, "trace-retry");
        assert_eq!(mirrored.duration_ms, 17);
        let pending: i64 = reopened
            .conn
            .query_row(
                "SELECT COUNT(*) FROM broker_event_sink_outbox WHERE event_id = ?1",
                [event_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, 0);
    }

    #[test]
    fn unresolved_conflict_keeps_start_and_all_file_paths_until_resolution() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
                 VALUES (1, '/repo/1', 'agent/1', 'adopted', 'active', ?1, ?1, ?1)",
                [utc_now_ms()],
            )
            .unwrap();

        for path in ["src/a.rs", "src/b.rs"] {
            let mut conflict =
                NewBrokerEvent::new(BrokerStage::ConflictDetected, BrokerOutcome::Conflict, 1);
            conflict.session_id = Some(1);
            conflict.conflicted_files = vec![path.into()];
            store
                .record_broker_event(repository.path(), conflict)
                .unwrap();
        }
        let (started_at, files) = store
            .unresolved_conflict(1)
            .unwrap()
            .expect("conflict episode is open");
        assert!(started_at <= utc_now_ms());
        assert_eq!(files, ["src/a.rs", "src/b.rs"]);

        let mut resolved = NewBrokerEvent::new(BrokerStage::ConflictResolved, BrokerOutcome::Ok, 3);
        resolved.session_id = Some(1);
        store
            .record_broker_event(repository.path(), resolved)
            .unwrap();
        assert!(store.unresolved_conflict(1).unwrap().is_none());
    }

    #[test]
    fn train_conflict_bisection_remains_open_until_a_conflict_resolved_event() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
                 VALUES (1, '/repo/1', 'agent/1', 'spawned', 'active', ?1, ?1, ?1)",
                [utc_now_ms()],
            )
            .unwrap();
        let mut bisected =
            NewBrokerEvent::new(BrokerStage::TrainBisect, BrokerOutcome::Bisected, 20);
        bisected.session_id = Some(1);
        bisected.conflicted_files = vec!["src/train-conflict.rs".into()];
        bisected.metadata = json!({"reason": "jj_conflict"});
        store
            .record_broker_event(repository.path(), bisected)
            .unwrap();

        let (started_at, files) = store
            .unresolved_conflict(1)
            .unwrap()
            .expect("train conflict remains open until the session syncs cleanly");
        assert!(started_at <= utc_now_ms());
        assert_eq!(files, ["src/train-conflict.rs"]);

        let mut resolved =
            NewBrokerEvent::new(BrokerStage::ConflictResolved, BrokerOutcome::Ok, 35);
        resolved.session_id = Some(1);
        store
            .record_broker_event(repository.path(), resolved)
            .unwrap();
        assert!(store.unresolved_conflict(1).unwrap().is_none());
    }

    #[test]
    fn every_vcs_stage_is_persisted_with_trace_duration_and_file_attribution() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let stages = [
            BrokerStage::WorkspaceCreate,
            BrokerStage::AgentExec,
            BrokerStage::RebaseSync,
            BrokerStage::ConflictDetected,
            BrokerStage::ConflictResolved,
            BrokerStage::GateRun,
            BrokerStage::TrainAssemble,
            BrokerStage::TrainBisect,
            BrokerStage::PrPush,
        ];
        let mut expected = Vec::new();
        for (index, stage) in stages.into_iter().enumerate() {
            let mut event = NewBrokerEvent::new(
                stage,
                if matches!(stage, BrokerStage::ConflictDetected) {
                    BrokerOutcome::Conflict
                } else if matches!(stage, BrokerStage::TrainBisect) {
                    BrokerOutcome::Bisected
                } else {
                    BrokerOutcome::Ok
                },
                i64::try_from(index + 1).unwrap(),
            );
            event.trace_id = Some("trace-stage-loop".into());
            event.session_id = None;
            event.train_id = Some("train-stage-loop".into());
            event.base_target_sha = Some("base-sha".into());
            event.head_commit_sha = Some("head-sha".into());
            event.conflicted_files = if matches!(
                stage,
                BrokerStage::ConflictDetected | BrokerStage::TrainBisect
            ) {
                vec!["src/conflicted.rs".into()]
            } else {
                Vec::new()
            };
            event.metadata = json!({"sequence": index});
            expected.push((
                stage.as_str(),
                event.duration_ms,
                event.conflicted_files.clone(),
            ));
            store.record_broker_event(repository.path(), event).unwrap();
        }

        let rows: Vec<BrokerEvent> = {
            let mut statement = store
                .conn
                .prepare(
                    "SELECT event_id, ts_utc, trace_id, session_id, train_id, jj_change_id,
                        stage, outcome, duration_ms, base_target_sha, head_commit_sha,
                        files_touched_count, conflicted_files_json, metadata_json
                 FROM broker_events ORDER BY event_id",
                )
                .unwrap();
            statement
                .query_map([], broker_event_from_row)
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(rows.len(), expected.len());
        for (row, (stage, duration, files)) in rows.iter().zip(expected) {
            assert_eq!(row.trace_id, "trace-stage-loop");
            assert_eq!(row.stage.as_str(), stage);
            assert_eq!(row.duration_ms, duration);
            assert_eq!(row.conflicted_files_json, files);
            assert!(crate::audit::parse_utc_ms(&row.ts_utc).is_some());
        }

        let jsonl =
            std::fs::read_to_string(repository.path().join(".aethyme/telemetry/events.jsonl"))
                .unwrap();
        let mirrored = jsonl
            .lines()
            .map(|line| serde_json::from_str::<BrokerEvent>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(mirrored.len(), stages.len());
        assert_eq!(
            mirrored
                .iter()
                .map(|event| event.event_id)
                .collect::<Vec<_>>(),
            rows.iter().map(|event| event.event_id).collect::<Vec<_>>()
        );
        assert_eq!(
            mirrored[3].conflicted_files_json,
            vec!["src/conflicted.rs".to_owned()]
        );
    }

    #[test]
    fn optimization_metrics_compute_compression_percentiles_starvation_and_hotspots() {
        let repository = tempfile::tempdir().unwrap();
        init_repository(repository.path());
        std::fs::create_dir_all(repository.path().join(".aethyme")).unwrap();
        std::fs::write(
            repository.path().join(".aethyme/config.toml"),
            "[metrics]\nstarvation_rebase_count = 5\nstarvation_age_hours = 24\n",
        )
        .unwrap();
        let mut store = BrokerStore::open_in_repo(repository.path()).unwrap();
        let now = utc_now_ms();
        for id in 1..=3 {
            store.conn.execute(
                "INSERT INTO sessions (id, worktree_path, branch, origin, status, created_at, updated_at, last_activity_at)
                 VALUES (?1, ?2, ?3, 'adopted', 'active', ?4, ?4, ?4)",
                params![id, format!("/repo/{id}"), format!("agent/{id}"), if id == 3 { now - 25 * 3_600_000 } else { now }],
            ).unwrap();
        }

        let add = |store: &mut BrokerStore,
                   session_id: i64,
                   stage: BrokerStage,
                   outcome: BrokerOutcome,
                   duration_ms: i64,
                   train_id: Option<&str>,
                   files: &[&str],
                   metadata: serde_json::Value| {
            let mut event = NewBrokerEvent::new(stage, outcome, duration_ms);
            event.session_id = Some(session_id);
            event.train_id = train_id.map(str::to_owned);
            event.conflicted_files = files.iter().map(|path| (*path).to_owned()).collect();
            event.metadata = metadata;
            store.record_broker_event(repository.path(), event).unwrap();
        };
        for session_id in [1, 2] {
            add(
                &mut store,
                session_id,
                BrokerStage::WorkspaceCreate,
                BrokerOutcome::Ok,
                1,
                None,
                &[],
                json!({}),
            );
            add(
                &mut store,
                session_id,
                BrokerStage::RebaseSync,
                BrokerOutcome::Ok,
                5,
                None,
                &[],
                json!({"rebased": true}),
            );
            add(
                &mut store,
                session_id,
                BrokerStage::PrPush,
                BrokerOutcome::Ok,
                9,
                Some("train-metrics"),
                &[],
                json!({"pr_number": 12}),
            );
        }
        add(
            &mut store,
            1,
            BrokerStage::ConflictDetected,
            BrokerOutcome::Conflict,
            1,
            None,
            &["src/lib.rs", "Cargo.toml"],
            json!({}),
        );
        add(
            &mut store,
            1,
            BrokerStage::ConflictDetected,
            BrokerOutcome::Conflict,
            2,
            None,
            &["src/lib.rs"],
            json!({}),
        );
        add(
            &mut store,
            1,
            BrokerStage::ConflictResolved,
            BrokerOutcome::Ok,
            45,
            None,
            &[],
            json!({}),
        );
        for duration in [10, 20, 30] {
            add(
                &mut store,
                1,
                BrokerStage::GateRun,
                BrokerOutcome::Ok,
                duration,
                Some("train-metrics"),
                &[],
                json!({"gate": "rust"}),
            );
        }
        add(
            &mut store,
            2,
            BrokerStage::TrainBisect,
            BrokerOutcome::Bisected,
            0,
            Some("train-metrics"),
            &["src/lib.rs"],
            json!({"reason": "jj_conflict"}),
        );
        add(
            &mut store,
            3,
            BrokerStage::RebaseSync,
            BrokerOutcome::Conflict,
            7,
            None,
            &["src/lib.rs"],
            json!({"rebased": false}),
        );
        add(
            &mut store,
            3,
            BrokerStage::ConflictDetected,
            BrokerOutcome::Conflict,
            2,
            None,
            &["src/lib.rs"],
            json!({}),
        );

        let since = format_utc_ms(now - 3_600_000);
        let metrics = store
            .broker_optimization_metrics(repository.path(), &since, 3_600, None)
            .unwrap();
        assert_eq!(metrics["throughput"]["sessions_pushed"], 2);
        assert_eq!(metrics["throughput"]["sessions_completed"], 2);
        assert_eq!(metrics["throughput"]["consolidated_prs_pushed"], 1);
        assert_eq!(metrics["throughput"]["compression_ratio"], 2.0);
        assert_eq!(
            metrics["latency_ms"]["session_lead_time"]["sample_count"],
            2
        );
        assert_eq!(metrics["latency_ms"]["gate_execution"]["p50"], 20);
        assert_eq!(metrics["latency_ms"]["gate_execution"]["p95"], 30);
        assert_eq!(metrics["latency_ms"]["gate_execution"]["p99"], 30);
        assert_eq!(metrics["conflicts"]["conflict_rate_pct"], 200.0 / 3.0);
        assert_eq!(metrics["conflicts"]["sessions_with_rebase_attempt"], 3);
        assert_eq!(
            metrics["conflicts"]["conflict_hotspots"][0]["path"],
            "src/lib.rs"
        );
        assert_eq!(metrics["conflicts"]["conflict_hotspots"][0]["count"], 4);
        assert_eq!(metrics["conflicts"]["train_bisections"], 1);
        assert_eq!(metrics["starvation"]["count"], 1);
        assert_eq!(metrics["starvation"]["sessions"][0]["session_id"], 3);
    }
}
