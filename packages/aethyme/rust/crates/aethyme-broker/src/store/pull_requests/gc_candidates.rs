//! Garbage collection candidates and gate expiry.

use super::*;

impl BrokerStore {
    /// Exact database rows eligible under the retention cutoffs. Protection
    /// predicates live in SQL so planning and apply can share one definition.
    pub fn gc_row_candidates(
        &self,
        event_cutoff: i64,
        gate_cutoff: i64,
        queue_cutoff: i64,
    ) -> Result<Vec<crate::GcRowCandidate>, BrokerError> {
        Self::gc_row_candidates_on(
            &self.conn,
            event_cutoff,
            gate_cutoff,
            queue_cutoff,
            None,
            true,
        )
    }

    /// The row inventory used by health summaries. Health reports counts and
    /// estimates but cannot authorize deletion, so it does not read every
    /// candidate row back in full merely to compute apply-time fingerprints.
    pub(crate) fn gc_row_candidates_for_health(
        &self,
        event_cutoff: i64,
        gate_cutoff: i64,
        queue_cutoff: i64,
    ) -> Result<Vec<crate::GcRowCandidate>, BrokerError> {
        Self::gc_row_candidates_on(
            &self.conn,
            event_cutoff,
            gate_cutoff,
            queue_cutoff,
            None,
            false,
        )
    }

    /// The oldest gate result rows the unattended expiry lane may remove:
    /// the reviewed selection, bounded by `limit`, with each row's content
    /// fingerprint so `delete_gc_rows` re-checks the exact row it reads.
    pub(crate) fn gate_expiry_candidates(
        &self,
        gate_cutoff: i64,
        limit: usize,
        after_id: i64,
    ) -> Result<Vec<crate::GcRowCandidate>, BrokerError> {
        let mut rows = Self::gc_gate_candidates_on(
            &self.conn,
            gate_cutoff,
            None,
            GateSelection {
                limit: Some(limit),
                keep_clear_markers_over_older_rows: true,
                after_id: Some(after_id),
            },
        )?;
        attach_gc_row_content_fingerprints(&self.conn, &mut rows)?;
        Ok(rows)
    }

    /// Why gate result rows are not due, for telemetry: `(total, aged,
    /// aged_open_session, aged_clear_marker_kept)`.
    pub(crate) fn gate_expiry_kept_counts(
        &self,
        gate_cutoff: i64,
    ) -> Result<(u64, u64, u64, u64), BrokerError> {
        let count = |sql: &str| -> Result<u64, BrokerError> {
            Ok(self
                .conn
                .query_row(sql, [gate_cutoff], |row| row.get::<_, i64>(0))?
                .max(0) as u64)
        };
        let total = self
            .conn
            .query_row("SELECT COUNT(*) FROM gate_results", [], |row| {
                row.get::<_, i64>(0)
            })?
            .max(0) as u64;
        let aged = count("SELECT COUNT(*) FROM gate_results r WHERE r.created_at < ?1")?;
        let open = count(
            "SELECT COUNT(*) FROM gate_results r
             WHERE r.created_at < ?1
               AND EXISTS (SELECT 1 FROM sessions s
                           WHERE s.id = r.session_id AND s.cleanup_state = 'open')",
        )?;
        let guarded = count(&format!(
            "SELECT COUNT(*) FROM gate_results r
             WHERE r.created_at < ?1
               AND NOT EXISTS (SELECT 1 FROM sessions s
                               WHERE s.id = r.session_id AND s.cleanup_state = 'open')
               AND NOT (1 = 1 {GATE_CLEAR_MARKER_GUARD_SQL})"
        ))?;
        Ok((total, aged, open, guarded))
    }
}
