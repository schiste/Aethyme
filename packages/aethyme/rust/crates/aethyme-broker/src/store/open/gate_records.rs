//! Gate definitions and purging leases.

use super::*;

impl BrokerStore {
    /// Retention sweep for databases written before leases were purged on
    /// clean: drop lease rows whose session is already `cleaned`. Returns
    /// the number removed. Steady-state this is a no-op because
    /// [`Self::set_session_status`] now purges in the same transaction.
    pub fn purge_leases_of_cleaned_sessions(&mut self) -> Result<usize, BrokerError> {
        let removed = self.conn.execute(
            "DELETE FROM leases WHERE session_id IN
                 (SELECT id FROM sessions WHERE status = 'cleaned')",
            [],
        )?;
        Ok(removed)
    }

    // ── gates ─────────────────────────────────────────────────────────

    /// Sync the gate-definition snapshot from parsed `gates.toml` content.
    pub fn upsert_gate(&mut self, gate: &GateDef) -> Result<(), BrokerError> {
        self.conn.execute(
            "INSERT INTO gates (name, command, cost_tier, triggers_json, resources_json,
                                resource_ttl_seconds, resource_wait_seconds,
                                managed_cache_json, definition_hash, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (name) DO UPDATE SET command = excluded.command,
                                              cost_tier = excluded.cost_tier,
                                              triggers_json = excluded.triggers_json,
                                              resources_json = excluded.resources_json,
                                              resource_ttl_seconds = excluded.resource_ttl_seconds,
                                              resource_wait_seconds = excluded.resource_wait_seconds,
                                              managed_cache_json = excluded.managed_cache_json,
                                              definition_hash = excluded.definition_hash,
                                              updated_at = excluded.updated_at",
            params![
                gate.name,
                gate.command,
                gate.cost_tier,
                gate.triggers_json,
                gate.resources_json,
                gate.resource_ttl_seconds,
                gate.resource_wait_seconds,
                gate.managed_cache_json,
                gate.definition_hash,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn gates(&self) -> Result<Vec<GateDef>, BrokerError> {
        let mut stmt = self.conn.prepare(
            "SELECT name, command, cost_tier, triggers_json, resources_json,
                    resource_ttl_seconds, resource_wait_seconds, managed_cache_json,
                    definition_hash, updated_at
             FROM gates ORDER BY cost_tier, name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(GateDef {
                name: row.get(0)?,
                command: row.get(1)?,
                cost_tier: row.get(2)?,
                triggers_json: row.get(3)?,
                resources_json: row.get(4)?,
                resource_ttl_seconds: row.get(5)?,
                resource_wait_seconds: row.get(6)?,
                managed_cache_json: row.get(7)?,
                definition_hash: row.get(8)?,
                updated_at: row.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Record a gate run; emits `gate.<status>` in the same transaction.
    /// The machine environment is left unrecorded (NULL): use
    /// [`Self::record_gate_result_with_environment`] for an executed run.
    pub fn record_gate_result(&mut self, result: &NewGateResult) -> Result<i64, BrokerError> {
        self.record_gate_result_with_environment(result, &GateEnvironment::default())
    }
}
