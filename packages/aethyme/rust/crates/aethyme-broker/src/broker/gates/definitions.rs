//! Loading gate definitions and syncing them to the store.

use super::*;

impl Broker {
    /// Load gates.toml and sync the definition snapshot so recorded
    /// results stay interpretable after config edits.
    ///
    /// Callers that run gates load them here, and so do selection-only
    /// callers (`gates affected`, semantic advice), which run nothing. Either
    /// way this is where the checkout's policy must be trusted: nothing is
    /// synced or selected from an untrusted policy.
    pub(crate) fn load_and_sync_gates_from(
        &mut self,
        config_root: &Path,
    ) -> Result<Vec<crate::gates::Gate>, BrokerOpError> {
        let gates = crate::gates::load_gates(config_root)?;
        let prepare = crate::preparation::load_config(config_root)?;
        let policy = gate_trust::GatePolicy::from_parts(&gates, prepare.as_ref());
        self.require_trusted_policy(&policy, None)?;
        self.sync_gate_definitions(&gates)?;
        Ok(gates)
    }

    /// Load gates.toml as committed at `commit` and sync its definitions.
    /// `None` means the commit has no gate configuration.
    pub(crate) fn load_and_sync_gates_at_commit(
        &mut self,
        commit: &str,
    ) -> Result<Option<Vec<crate::gates::Gate>>, BrokerOpError> {
        let Some(text) = self.repo_handle().config_toml_at_commit(commit, "gates")? else {
            return Ok(None);
        };
        let gates = crate::gates::parse_gates(&text)?;
        self.sync_gate_definitions(&gates)?;
        Ok(Some(gates))
    }

    pub(crate) fn sync_gate_definitions(
        &mut self,
        gates: &[crate::gates::Gate],
    ) -> Result<(), BrokerOpError> {
        for gate in gates {
            self.store.upsert_gate(&crate::types::GateDef {
                name: gate.name.clone(),
                command: gate.command.clone(),
                cost_tier: gate.cost,
                triggers_json: serde_json::to_string(&gate.triggers)?,
                resources_json: serde_json::to_string(&gate.resources)?,
                resource_ttl_seconds: gate.resource_ttl_seconds as i64,
                resource_wait_seconds: gate.resource_wait_seconds as i64,
                managed_cache_json: gate
                    .managed_cache
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                definition_hash: gate.definition_hash.clone(),
                updated_at: 0,
            })?;
        }
        Ok(())
    }
}
