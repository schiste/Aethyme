//! Recent history used for recommendations.

use super::*;

impl BrokerStore {
    /// Newest-first bounded input for repository-quality recommendation
    /// producers. Unlike the operator history page, this includes conflict
    /// rows and reads no task or command data.
    pub(crate) fn recent_merge_history(
        &self,
        limit: usize,
    ) -> Result<Vec<MergeQueueEntry>, BrokerError> {
        let limit = limit.clamp(1, crate::RECOMMENDATION_HISTORY_LIMIT);
        let mut stmt = self
            .conn
            .prepare(&format!("{MERGE_SELECT} ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit as i64], merge_from_row)?;
        rows.map(|row| row?).collect()
    }

    pub(crate) fn recent_gate_results_for_recommendations(
        &self,
        limit: usize,
    ) -> Result<Vec<GateResult>, BrokerError> {
        let limit = limit.clamp(1, crate::RECOMMENDATION_GATE_HISTORY_LIMIT);
        let mut stmt = self.conn.prepare(&format!(
            "{GATE_RESULT_SELECT} WHERE cleared_at IS NULL ORDER BY id DESC LIMIT ?1"
        ))?;
        let rows = stmt.query_map([limit as i64], gate_result_from_row)?;
        rows.map(|row| row?).collect()
    }

    pub(crate) fn recent_leases_for_recommendations(
        &self,
        limit: usize,
    ) -> Result<Vec<Lease>, BrokerError> {
        let limit = limit.clamp(1, crate::RECOMMENDATION_HISTORY_LIMIT);
        let mut stmt = self
            .conn
            .prepare(&format!("{LEASE_SELECT} ORDER BY id DESC LIMIT ?1"))?;
        let rows = stmt.query_map([limit as i64], lease_from_row)?;
        rows.map(|row| row?).collect()
    }
}
