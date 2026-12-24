//! Aggregate timing metrics from broker events.

use super::*;

impl BrokerStore {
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
