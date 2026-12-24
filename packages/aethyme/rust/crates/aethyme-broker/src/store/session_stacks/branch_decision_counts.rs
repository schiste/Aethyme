//! Count remote branch cleanup decisions.

use super::*;

impl BrokerStore {
    /// `(outcome, reason, count)` over every recorded decision.
    pub(crate) fn remote_branch_decision_counts(
        &self,
    ) -> Result<Vec<(String, String, u64)>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT outcome, reason, COUNT(*) FROM remote_branch_cleanup
             GROUP BY outcome, reason ORDER BY outcome, reason",
        )?;
        let rows = stmt.query_map([], |row| {
            let count: i64 = row.get(2)?;
            Ok((row.get(0)?, row.get(1)?, u64::try_from(count).unwrap_or(0)))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}
