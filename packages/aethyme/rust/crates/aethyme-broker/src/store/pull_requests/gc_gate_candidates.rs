//! Gate results and logs that may be collected.

use super::*;

impl BrokerStore {
    /// Whether any gate result row still names the log file `name`, matched on
    /// the file name alone (and over-matching on SQL wildcards, which only
    /// keeps more logs): a log some row names is a cache hit's log.
    pub(crate) fn gate_log_named_by_any_row(&self, name: &str) -> Result<bool, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM gate_results
                           WHERE log_path = ?1 OR log_path LIKE ?2)",
            rusqlite::params![name, format!("%/{name}")],
            |row| row.get::<_, bool>(0),
        )?)
    }

    /// The gate result rows past `gate_cutoff` whose session is not open (or
    /// is missing). This is the one selection `gc plan`, `gc apply` and the
    /// unattended expiry lane share; `selection` only narrows it.
    pub(super) fn gc_gate_candidates_on(
        conn: &rusqlite::Connection,
        gate_cutoff: i64,
        gate_ids: Option<&[i64]>,
        selection: GateSelection,
    ) -> Result<Vec<crate::GcRowCandidate>, BrokerError> {
        use crate::{GcRowCandidate, GcRowKind};

        let mut gate_sql = String::from(
            "SELECT r.id, r.created_at,
                    length(r.gate_name) + length(r.tree_hash)
                      + COALESCE(length(r.definition_hash), 0)
                      + COALESCE(length(r.log_path), 0) + 96,
                    r.log_path
             FROM gate_results r
             WHERE r.created_at < ?1
               AND NOT EXISTS (
                   SELECT 1 FROM sessions s
                   WHERE s.id = r.session_id AND s.cleanup_state = 'open'
               )",
        );
        let mut gate_parameters = vec![rusqlite::types::Value::Integer(gate_cutoff)];
        let mut next_parameter = 2;
        append_gc_id_filter(
            &mut gate_sql,
            "r.id",
            gate_ids,
            &mut next_parameter,
            &mut gate_parameters,
        );
        if let Some(after_id) = selection.after_id {
            gate_sql.push_str(&format!(" AND r.id > {after_id}"));
        }
        if selection.keep_clear_markers_over_older_rows {
            gate_sql.push_str(GATE_CLEAR_MARKER_GUARD_SQL);
        }
        gate_sql.push_str(" ORDER BY r.id");
        if let Some(limit) = selection.limit {
            gate_sql.push_str(&format!(" LIMIT {limit}"));
        }
        let mut gates = conn.prepare(&gate_sql)?;
        let rows = gates.query_map(rusqlite::params_from_iter(gate_parameters.iter()), |row| {
            Ok(GcRowCandidate {
                kind: GcRowKind::GateResult,
                id: row.get(0)?,
                recorded_at: row.get(1)?,
                estimated_bytes: row.get::<_, i64>(2)?.max(0) as u64,
                gate_log_path: row.get(3)?,
                content_fingerprint: None,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
