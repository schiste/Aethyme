use super::*;
impl BrokerStore {
    /// Gate rows for the insights report.
    /// Gate runs recorded at or after `since_ms` (0 reads all history), so the
    /// gate figures cover the same window as the funnel beside them.
    pub(crate) fn insight_gate_rows_until(
        &self,
        since_ms: i64,
        until: i64,
    ) -> Result<Vec<crate::InsightGateRow>, BrokerError> {
        // The preflight writers record a zero-duration error without a process,
        // output or machine sample. Preserve the refusal for coordination counts.
        // An executed command can also finish within one millisecond.
        let mut stmt = self.conn.prepare(
            "SELECT gate_name, status, duration_ms, wait_duration_ms, first_output_ms, failure_class,
                    (status IN ('error', 'cancelled') AND duration_ms IS NULL
                    AND wait_duration_ms IS NOT NULL AND exit_code IS NULL
                    AND first_output_ms IS NULL AND COALESCE(output_bytes, 0) = 0)
                    OR (status = 'error' AND failure_class IN ('resource_contention', 'environment')
                    AND duration_ms = 0 AND exit_code IS NULL AND first_output_ms IS NULL
                    AND COALESCE(output_bytes, 0) = 0 AND cpu_count IS NULL
                    AND load_avg_1m_start IS NULL AND load_avg_1m_end IS NULL
                    AND free_disk_bytes_start IS NULL AND execution_profile_hash IS NULL)
                    AS preflight_refusal
             FROM gate_results WHERE created_at >= ?1 AND created_at < ?2 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([since_ms, until], |row| {
            let status: String = row.get(1)?;
            Ok(crate::InsightGateRow {
                gate_name: row.get(0)?,
                status: match status.as_str() {
                    "pass" => "pass",
                    "fail" => "fail",
                    "cancelled" => "cancelled",
                    _ => "error",
                },
                duration_ms: if row.get::<_, Option<bool>>(6)?.unwrap_or(false) {
                    None
                } else {
                    row.get(2)?
                },
                wait_duration_ms: row.get(3)?,
                first_output_ms: row.get(4)?,
                failure_class: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Coordinated operation outcome counts at or after `since_ms` (0 reads
    /// all history), for the insights report.
    pub(crate) fn insight_operation_counts_until(
        &self,
        since_ms: i64,
        until: i64,
    ) -> Result<(u64, u64, u64), BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT status, COUNT(*) FROM coordinated_operations
             WHERE status IN ('succeeded','failed','outcome_unknown') AND created_at >= ?1 AND created_at < ?2
             GROUP BY status",
        )?;
        let rows = stmt.query_map([since_ms, until], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut succeeded = 0;
        let mut failed = 0;
        let mut unknown = 0;
        for row in rows {
            let (status, count) = row?;
            match status.as_str() {
                "succeeded" => succeeded = count,
                "failed" => failed = count,
                "outcome_unknown" => unknown = count,
                _ => {}
            }
        }
        Ok((
            succeeded.max(0) as u64,
            failed.max(0) as u64,
            unknown.max(0) as u64,
        ))
    }

    /// Active milliseconds and signal count per session, in one query.
    ///
    /// An open interval is bounded by its own `last_signal_at` rather than by
    /// `now`: its duration is not yet known, and crediting it with the time
    /// since the last signal would make a session that has been idle for a day
    /// look like it was worked on for a day.
    pub(crate) fn activity_until(
        &self,
        until: i64,
    ) -> Result<BTreeMap<i64, (i64, u64)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT session_id,
                    SUM(CASE WHEN ended_at IS NULL
                             THEN MAX(last_signal_at - started_at, 0)
                             ELSE MAX(ended_at - started_at, 0) END),
                    SUM(signals)
             FROM session_activity WHERE last_signal_at < ?1 AND (ended_at IS NULL OR ended_at < ?1)
             GROUP BY session_id",
        )?;
        let rows = stmt.query_map([until], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
            ))
        })?;
        let mut totals = BTreeMap::new();
        for row in rows {
            let (session_id, (active_ms, signals)) = row?;
            totals.insert(session_id, (active_ms, signals.max(0) as u64));
        }
        Ok(totals)
    }
}

// Legacy or stale revisions can still contribute to unallocated cost. Remove
// their join key in the in-memory projection only, never change the receipt.
impl BrokerStore {
    pub(crate) fn insight_turn_events(
        &self,
        since: i64,
        until: i64,
    ) -> Result<Vec<crate::Event>, BrokerError> {
        use crate::insights::turn::{EVENT, Turn};
        let mut stmt = self.conn.prepare(
            "SELECT e.id,e.schema_version,e.ts,e.session_id,e.payload_json,s.diff_base
             FROM events e LEFT JOIN sessions s ON s.id=e.session_id
             WHERE e.kind=?1 AND e.ts>=?2 AND e.ts<?3",
        )?;
        let rows = stmt.query_map(params![EVENT, since, until], |row| {
            let base: Option<String> = row.get(5)?;
            let mut payload_json: Option<String> = row.get(4)?;
            if let Some(mut receipt) = payload_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<Turn>(json).ok())
                && receipt.revision != base.as_deref().map(crate::insights::turn::digest)
            {
                receipt.revision = None;
                payload_json = serde_json::to_string(&receipt).ok();
            }
            Ok(crate::Event {
                id: row.get(0)?,
                schema_version: row.get(1)?,
                ts: row.get(2)?,
                session_id: row.get(3)?,
                payload_json,
                kind: EVENT.into(),
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
