//! Look up and clear cached gate results.

use super::*;

impl BrokerStore {
    /// Mark conclusive failing gate results cleared without removing their
    /// historical rows. Cleared rows stop satisfying the active cache.
    pub(crate) fn clear_cached_test_failures(
        &mut self,
        gate_name: &str,
        tree_hash: &str,
        reason: &str,
    ) -> Result<Vec<i64>, BrokerError> {
        let now = now_ms();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids = {
            let mut stmt = tx.prepare(
                "SELECT id FROM gate_results
                 WHERE gate_name = ?1 AND tree_hash = ?2
                   AND status = 'fail' AND failure_class = 'test_failure'
                   AND cleared_at IS NULL
                 ORDER BY id",
            )?;
            stmt.query_map(params![gate_name, tree_hash], |row| row.get::<_, i64>(0))?
                .collect::<Result<Vec<_>, _>>()?
        };
        for id in &ids {
            tx.execute(
                "UPDATE gate_results
                 SET cleared_at = ?1, cleared_reason = ?2
                 WHERE id = ?3 AND cleared_at IS NULL",
                params![now, reason, id],
            )?;
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Cache lookup: the most recent conclusive, uncleared result for this
    /// gate against this exact tree. Passes are conclusive; failures are only
    /// conclusive when classified as real test failures. Cancelled, error,
    /// infra-classified, legacy unclassified fail, and cleared rows never
    /// satisfy the cache.
    pub fn cached_gate_result(
        &self,
        gate_name: &str,
        tree_hash: &str,
    ) -> Result<Option<GateResult>, BrokerError> {
        let result = self
            .conn
            .query_row(
                &format!(
                    "{GATE_RESULT_SELECT}
                    WHERE gate_name = ?1 AND tree_hash = ?2 AND cleared_at IS NULL
                      AND NOT EXISTS (
                          SELECT 1 FROM gate_results cleared
                          WHERE cleared.gate_name = gate_results.gate_name
                            AND cleared.tree_hash = gate_results.tree_hash
                            AND cleared.cleared_at IS NOT NULL
                            AND cleared.id > gate_results.id
                      )
                      AND (status = 'pass'
                           OR (status = 'fail' AND failure_class = 'test_failure'))
                     ORDER BY id DESC LIMIT 1"
                ),
                params![gate_name, tree_hash],
                gate_result_from_row,
            )
            .optional()?;
        result.transpose()
    }

    /// Definition-bound cache lookup used by execution. Cleared results remain
    /// in gate history but cannot satisfy this lookup.
    pub fn cached_gate_result_for_definition(
        &self,
        gate_name: &str,
        tree_hash: &str,
        definition_hash: &str,
    ) -> Result<Option<GateResult>, BrokerError> {
        let result = self
            .conn
            .query_row(
                &format!(
                    "{GATE_RESULT_SELECT}
                    WHERE gate_name = ?1 AND tree_hash = ?2 AND definition_hash = ?3
                      AND cleared_at IS NULL
                      AND NOT EXISTS (
                          SELECT 1 FROM gate_results cleared
                          WHERE cleared.gate_name = gate_results.gate_name
                            AND cleared.tree_hash = gate_results.tree_hash
                            AND cleared.definition_hash = gate_results.definition_hash
                            AND cleared.cleared_at IS NOT NULL
                            AND cleared.id > gate_results.id
                      )
                      AND (
                            status = 'pass'
                            OR (status = 'fail' AND failure_class = 'test_failure')
                       )
                     ORDER BY id DESC LIMIT 1"
                ),
                params![gate_name, tree_hash, definition_hash],
                gate_result_from_row,
            )
            .optional()?;
        result.transpose()
    }

    /// Cache lookup bound to the exact execution profile that produced the
    /// verdict. Rows from before profile tracking (or runs whose profile could
    /// not be captured) cannot satisfy this lookup.
    pub fn cached_gate_result_for_execution_profile(
        &self,
        gate_name: &str,
        tree_hash: &str,
        definition_hash: &str,
        execution_profile_hash: &str,
    ) -> Result<Option<GateResult>, BrokerError> {
        let result = self
            .conn
            .query_row(
                &format!(
                    "{GATE_RESULT_SELECT}
                    WHERE gate_name = ?1 AND tree_hash = ?2 AND definition_hash = ?3
                      AND execution_profile_hash = ?4 AND cleared_at IS NULL
                      AND NOT EXISTS (
                          SELECT 1 FROM gate_results cleared
                          WHERE cleared.gate_name = gate_results.gate_name
                            AND cleared.tree_hash = gate_results.tree_hash
                            AND cleared.definition_hash = gate_results.definition_hash
                            AND cleared.execution_profile_hash = gate_results.execution_profile_hash
                            AND cleared.cleared_at IS NOT NULL
                            AND cleared.id > gate_results.id
                      )
                      AND (
                            status = 'pass'
                            OR (status = 'fail' AND failure_class = 'test_failure')
                       )
                     ORDER BY id DESC LIMIT 1"
                ),
                params![
                    gate_name,
                    tree_hash,
                    definition_hash,
                    execution_profile_hash
                ],
                gate_result_from_row,
            )
            .optional()?;
        result.transpose()
    }
}
