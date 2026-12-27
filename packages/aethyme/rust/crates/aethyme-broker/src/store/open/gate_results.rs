//! Record gate results with their environment.

use super::*;

impl BrokerStore {
    /// Record a gate run together with the machine conditions it ran under.
    pub fn record_gate_result_with_environment(
        &mut self,
        result: &NewGateResult,
        environment: &GateEnvironment,
    ) -> Result<i64, BrokerError> {
        self.record_gate_result_with_execution_profile(result, environment, None)
    }

    /// Record an executed gate result with the profile used by the cache key.
    /// A missing profile is preserved as NULL and can never satisfy the
    /// execution-profile cache lookup.
    pub fn record_gate_result_with_execution_profile(
        &mut self,
        result: &NewGateResult,
        environment: &GateEnvironment,
        cache_provenance: Option<&crate::GateCacheProvenance>,
    ) -> Result<i64, BrokerError> {
        self.record_gate_result_with_execution_profile_and_cache_bypass(
            result,
            environment,
            cache_provenance,
            None,
        )
    }

    /// Record a gate result and, when requested, atomically keep that result
    /// out of the reusable verdict cache.
    pub fn record_gate_result_with_execution_profile_and_cache_bypass(
        &mut self,
        result: &NewGateResult,
        environment: &GateEnvironment,
        cache_provenance: Option<&crate::GateCacheProvenance>,
        cache_bypass_reason: Option<&str>,
    ) -> Result<i64, BrokerError> {
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO gate_results (gate_name, tree_hash, definition_hash, status,
                                       failure_class, exit_code, duration_ms, log_path,
                                       session_id, created_at, wait_duration_ms,
                                       first_output_ms, output_bytes, load_avg_1m_start,
                                       load_avg_1m_end, cpu_count, free_disk_bytes_start,
                                       execution_profile_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15,
                     ?16, ?17, ?18)",
            params![
                result.gate_name,
                result.tree_hash,
                result.definition_hash,
                result.status.as_str(),
                result.failure_class.map(|class| class.as_str()),
                result.exit_code,
                result.duration_ms,
                result.log_path,
                result.session_id,
                now,
                result.wait_duration_ms,
                result.first_output_ms,
                result.output_bytes,
                environment.load_avg_1m_start,
                environment.load_avg_1m_end,
                environment.cpu_count,
                environment.free_disk_bytes_start,
                cache_provenance
                    .and_then(|provenance| provenance.execution_profile_digest.as_deref()),
            ],
        )?;
        let id = tx.last_insert_rowid();
        insert_event(
            &tx,
            now,
            &format!("gate.{}", result.status.as_str()),
            result.session_id,
            Some(&crate::events::gate_result_payload(
                &result.gate_name,
                &result.tree_hash,
                result.failure_class,
                id,
                cache_provenance,
            )),
        )?;
        if let Some(reason) = cache_bypass_reason {
            debug_assert_eq!(result.status, GateStatus::Fail);
            debug_assert_eq!(result.failure_class, Some(GateFailureClass::TestFailure));
            tx.execute(
                "UPDATE gate_results
                 SET cleared_at = ?1, cleared_reason = ?2
                 WHERE id = ?3",
                params![now, reason, id],
            )?;
        }
        tx.commit()?;
        Ok(id)
    }
}
