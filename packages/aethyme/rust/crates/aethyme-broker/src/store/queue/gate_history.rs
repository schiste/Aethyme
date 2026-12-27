//! Gate timeouts and execution totals.

use super::*;

impl BrokerStore {
    /// How many earlier runs of this gate definition on this tree timed out.
    ///
    /// A first timeout may be the host; a repeated one on an unchanged tree is
    /// evidence about the change, so the gate runner stops treating it as a
    /// host fault.
    pub fn gate_timeouts_for_tree(
        &self,
        gate_name: &str,
        tree_hash: &str,
        definition_hash: &str,
    ) -> Result<i64, BrokerError> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM gate_results
             WHERE gate_name = ?1 AND tree_hash = ?2 AND definition_hash = ?3
               AND failure_class = 'timeout'",
            params![gate_name, tree_hash, definition_hash],
            |row| row.get(0),
        )?)
    }

    /// Timeout history is profile-bound for the same reason as cache hits: a
    /// timeout in one toolchain must not classify the first timeout in a
    /// different environment as a verdict.
    pub fn gate_timeouts_for_execution_profile(
        &self,
        gate_name: &str,
        tree_hash: &str,
        definition_hash: &str,
        execution_profile_hash: Option<&str>,
    ) -> Result<i64, BrokerError> {
        let Some(execution_profile_hash) = execution_profile_hash else {
            // Unknown profiles cannot prove that a previous timeout came from
            // the same environment, so do not turn one into a code verdict.
            return Ok(0);
        };
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM gate_results
             WHERE gate_name = ?1 AND tree_hash = ?2 AND definition_hash = ?3
               AND failure_class = 'timeout'
               AND execution_profile_hash = ?4",
            params![
                gate_name,
                tree_hash,
                definition_hash,
                execution_profile_hash
            ],
            |row| row.get(0),
        )?)
    }

    /// Aggregate executed gate runs (pass/fail only): (gate, runs,
    /// total_duration_ms). For the metrics/kill-criterion report.
    pub fn gate_execution_totals(&self) -> Result<Vec<(String, i64, i64)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT gate_name, COUNT(*), SUM(COALESCE(duration_ms, 0))
             FROM gate_results WHERE status IN ('pass', 'fail')
             GROUP BY gate_name ORDER BY gate_name",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
