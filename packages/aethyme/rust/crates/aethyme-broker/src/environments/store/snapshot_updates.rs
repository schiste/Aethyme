//! Replacing namespaces, probes and snapshots.

use super::{
    EnvironmentPhase, EnvironmentRecord, EnvironmentStore, StoreError, load_record, now_ms,
};
use crate::environments::compile::CompiledEnvironment;
use crate::managed_services::ManagedServicePhase;
use rusqlite::{TransactionBehavior, params};
use std::path::Path;

impl EnvironmentStore {
    /// Record the namespace a reservation lease granted. Namespaces are
    /// unique across environments; a collision is an error, not a reuse.
    pub fn set_namespace(&mut self, env_id: &str, namespace: &str) -> Result<(), StoreError> {
        match self.conn.execute(
            "UPDATE environments SET namespace = ?2, updated_at = ?3 WHERE env_id = ?1",
            params![env_id, namespace, now_ms()],
        ) {
            Ok(0) => Err(StoreError::NotFound(env_id.into())),
            Ok(_) => Ok(()),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(StoreError::NamespaceTaken(namespace.into()))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Forget a component's instance after its rollback destroy succeeded:
    /// back to `intent` with no identity or receipt, so the next `up`
    /// provisions it again. Only for confirmed rollbacks; it bypasses phase
    /// topology on purpose.
    pub fn reset_component(&mut self, env_id: &str, component: &str) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE environment_components SET phase = ?3, identity_json = NULL,
               receipt_json = NULL, updated_at = ?4
             WHERE env_id = ?1 AND component = ?2",
            params![
                env_id,
                component,
                ManagedServicePhase::Intent.as_str(),
                now_ms()
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("{env_id}/{component}")));
        }
        Ok(())
    }

    /// Update only activity probes in an active or parked snapshot. The
    /// immediate transaction rechecks the full snapshot before changing it so
    /// this path cannot silently apply other runtime configuration changes.
    pub fn replace_activity_probes(
        &mut self,
        env_id: &str,
        snapshot: &CompiledEnvironment,
    ) -> Result<Option<EnvironmentRecord>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record =
            load_record(&tx, env_id)?.ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        if !matches!(
            record.phase,
            EnvironmentPhase::Active | EnvironmentPhase::Parked
        ) || record.snapshot.components.len() != snapshot.components.len()
        {
            return Ok(None);
        }
        let mut normalized = snapshot.clone();
        normalized.digest = record.snapshot.digest.clone();
        normalized.source = record.snapshot.source.clone();
        for (new, old) in normalized
            .components
            .iter_mut()
            .zip(&record.snapshot.components)
        {
            new.commands.activity_probe = old.commands.activity_probe.clone();
        }
        if normalized != record.snapshot {
            return Ok(None);
        }
        let snapshot_json = serde_json::to_string(snapshot)
            .map_err(|error| StoreError::Corrupt(error.to_string()))?;
        tx.execute(
            "UPDATE environments SET profile_digest = ?2, spec_snapshot_json = ?3, updated_at = ?4 WHERE env_id = ?1",
            params![env_id, snapshot.digest, snapshot_json, now_ms()],
        )?;
        let updated =
            load_record(&tx, env_id)?.ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        tx.commit()?;
        Ok(Some(updated))
    }

    /// Swap the recorded snapshot and source of a stopped environment, keeping
    /// its id, reservation, namespace and ports (#1217 hold-and-swap). Only a
    /// `parked` or `planned` environment can be swapped: nothing may be
    /// running from the old commands.
    pub fn replace_snapshot(
        &mut self,
        env_id: &str,
        snapshot: &CompiledEnvironment,
        worktree_root: &Path,
    ) -> Result<EnvironmentRecord, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record =
            load_record(&tx, env_id)?.ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        if !matches!(
            record.phase,
            EnvironmentPhase::Parked | EnvironmentPhase::Planned
        ) {
            return Err(StoreError::IllegalTransition {
                env_id: env_id.into(),
                from: record.phase.as_str(),
                to: "snapshot swap",
            });
        }
        let snapshot_json = serde_json::to_string(snapshot)
            .map_err(|error| StoreError::Corrupt(error.to_string()))?;
        tx.execute(
            "UPDATE environments SET profile_digest = ?2, spec_snapshot_json = ?3,
               worktree_root = ?4, updated_at = ?5 WHERE env_id = ?1",
            params![
                env_id,
                snapshot.digest,
                snapshot_json,
                worktree_root.to_string_lossy(),
                now_ms()
            ],
        )?;
        for component in &snapshot.components {
            tx.execute(
                "INSERT INTO environment_components (env_id, component, runtime, phase, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(env_id, component) DO NOTHING",
                params![
                    env_id,
                    component.name,
                    component.runtime.as_str(),
                    ManagedServicePhase::Intent.as_str(),
                    now_ms()
                ],
            )?;
        }
        let updated =
            load_record(&tx, env_id)?.ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        tx.commit()?;
        Ok(updated)
    }
}
