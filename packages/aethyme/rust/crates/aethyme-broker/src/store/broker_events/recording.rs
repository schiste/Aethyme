//! Record broker audit events and flush their sink.

use super::*;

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

    pub(in super::super) fn flush_broker_event_sink(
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
