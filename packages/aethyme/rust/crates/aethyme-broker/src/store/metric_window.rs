//! Read a bounded tail, then apply identical bounds even to out-of-order events.
use super::{BrokerError, BrokerStore, Event, event_from_row};
use crate::audit::BrokerEvent;
use crate::metric_window::{ROW_LIMIT, Report, Series};
use std::time::Instant;
mod payload;

impl BrokerStore {
    pub(crate) fn metric_events(
        &self,
        kind: &'static str,
        report: &mut Report,
    ) -> Result<Vec<Event>, BrokerError> {
        let _span = crate::phase_telemetry::span("metrics_event_history");
        let start = Instant::now();
        let mut stmt = self.conn.prepare(
            "SELECT id, schema_version, ts, kind, session_id, payload_json
             FROM events WHERE kind = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![kind, ROW_LIMIT + 1], event_from_row)?;
        let stats = report.series.entry(kind).or_default();
        let mut events = Vec::new();
        for row in rows {
            if stats.scanned == ROW_LIMIT {
                stats.truncated = true;
                break;
            }
            let event = row?;
            if select(stats, report.window, event.ts) {
                if payload::valid(&event) {
                    stats.include(event.ts);
                    events.push(event);
                } else {
                    stats.invalid += 1;
                }
            }
        }
        stats.read_us = start.elapsed().as_micros();
        Ok(events)
    }

    pub(crate) fn metric_gates(
        &self,
        report: &mut Report,
    ) -> Result<Vec<(String, i64, i64)>, BrokerError> {
        let _span = crate::phase_telemetry::span("metrics_gate_history");
        let start = Instant::now();
        let mut stmt = self.conn.prepare(
            "SELECT created_at, gate_name, duration_ms, status FROM gate_results ORDER BY id DESC LIMIT ?1")?;
        let mut rows = stmt.query([ROW_LIMIT + 1])?;
        let stats = report.series.entry("gates").or_default();
        let mut totals = std::collections::BTreeMap::<String, (i64, i64)>::new();
        while let Some(row) = rows.next()? {
            if stats.scanned == ROW_LIMIT {
                stats.truncated = true;
                break;
            }
            let ts = row.get(0)?;
            if !select(stats, report.window, ts) {
                continue;
            }
            if !matches!(row.get::<_, String>(3)?.as_str(), "pass" | "fail") {
                stats.excluded += 1;
                continue;
            }
            let Some(ms) = row.get::<_, Option<i64>>(2)?.filter(|n| *n >= 0) else {
                stats.invalid += 1;
                continue;
            };
            let (n, total) = totals.entry(row.get(1)?).or_default();
            if let Some(sum) = total.checked_add(ms) {
                *n += 1;
                *total = sum;
                stats.include(ts);
            } else {
                stats.invalid += 1;
            }
        }
        stats.read_us = start.elapsed().as_micros();
        Ok(totals
            .into_iter()
            .map(|(gate, (n, ms))| (gate, n, ms))
            .collect())
    }

    pub(super) fn metric_audit(
        &self,
        report: &mut Report,
    ) -> Result<Vec<BrokerEvent>, BrokerError> {
        let _span = crate::phase_telemetry::span("metrics_audit_history");
        let start = Instant::now();
        let mut stmt = self.conn.prepare(
            "SELECT event_id, ts_utc, trace_id, session_id, train_id, jj_change_id,
                    stage, outcome, duration_ms, base_target_sha, head_commit_sha,
                    files_touched_count, conflicted_files_json, metadata_json
             FROM broker_events ORDER BY event_id DESC LIMIT ?1",
        )?;
        let mut rows = stmt.query([ROW_LIMIT + 1])?;
        let stats = report.series.entry("optimization").or_default();
        let mut events = Vec::new();
        while let Some(row) = rows.next()? {
            if stats.scanned == ROW_LIMIT {
                stats.truncated = true;
                break;
            }
            let ts = row.get::<_, String>(1)?;
            let Some(at) = crate::audit::parse_utc_ms(&ts) else {
                stats.scanned += 1;
                stats.invalid += 1;
                continue;
            };
            if select(stats, report.window, at) {
                match super::broker_events::broker_event_from_row(row) {
                    Ok(event) => {
                        stats.include(at);
                        events.push(event);
                    }
                    Err(_) => stats.invalid += 1,
                }
            }
        }
        stats.read_us = start.elapsed().as_micros();
        events.reverse();
        Ok(events)
    }
}

fn select(stats: &mut Series, window: crate::insights::Window, ts: i64) -> bool {
    stats.scanned += 1;
    if (window.from_ms..window.until_ms).contains(&ts) {
        return true;
    }
    stats.excluded += 1;
    false
}

#[cfg(test)]
mod tests;
