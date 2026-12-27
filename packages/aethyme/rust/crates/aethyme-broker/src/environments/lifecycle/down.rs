//! Taking an environment down.

use super::{
    CAPACITY_GRANT, Lifecycle, LifecycleError, RESERVATION_GRANT, bindings_from, read_grant,
    remove_grant,
};
use crate::environments::drivers::{ComponentIdentity, driver_for};
use crate::environments::logs::remove_environment_directory;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord, StoreError};
use crate::resources::HostResourceError;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Instant;

impl Lifecycle {
    pub(in crate::environments) fn release_capacity(
        &mut self,
        env_id: &str,
    ) -> Result<(), LifecycleError> {
        if let Some(grant) = read_grant(&self.root, env_id, CAPACITY_GRANT) {
            match self.coordinator.release(
                &grant.lease.lease_id,
                grant.lease.generation,
                &grant.ownership_token,
            ) {
                Ok(_) | Err(HostResourceError::LeaseNotFound(_)) => {}
                Err(error) => return Err(error.into()),
            }
            remove_grant(&self.root, env_id, CAPACITY_GRANT);
        }
        let reservation = self.store.get(env_id)?.and_then(|r| r.reservation_lease_id);
        self.store
            .set_leases(env_id, reservation.as_deref(), None)?;
        Ok(())
    }

    /// Destroy an environment. `abandon` skips the drivers and records what
    /// may have leaked; it exists for resources that are already gone or that
    /// an operator removed by hand.
    pub fn down(
        &mut self,
        env_id: &str,
        abandon: Option<&str>,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let _operation = self.operation_lock(&record.env_id)?;
        let started = Instant::now();
        let result = self.down_locked(&record.env_id, abandon);
        // Only a real destroy is timed: an abandon skips the drivers.
        if record.phase != EnvironmentPhase::Destroyed && abandon.is_none() {
            self.record_timing(
                &record.repository,
                "down",
                &record.env_id,
                started,
                result.is_ok(),
            );
        }
        result
    }

    pub(super) fn down_locked(
        &mut self,
        env_id: &str,
        abandon: Option<&str>,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let env_id = record.env_id.clone();
        if record.phase == EnvironmentPhase::Destroyed {
            return Ok(record);
        }
        let record = if record.phase == EnvironmentPhase::Destroying {
            record
        } else if EnvironmentPhase::Destroying.may_follow(record.phase) {
            self.advance(
                &record,
                EnvironmentPhase::Destroying,
                abandon.map_or("down", |_| "abandon"),
                None,
            )?
        } else {
            return Err(LifecycleError::WrongPhase {
                env_id,
                phase: record.phase.as_str(),
                next: "wait for the current operation to finish, then retry".into(),
            });
        };
        let snapshot = record.snapshot.clone();
        let components = self.store.components(&env_id)?;
        if let Some(reason) = abandon {
            let possibly_leaked: Vec<Value> = components
                .iter()
                .map(|c| json!({"component": c.component, "phase": c.phase, "identity": c.identity, "receipt": c.receipt}))
                .collect();
            self.release_all(&env_id)?;
            let detail = json!({"reason": reason, "possibly_leaked": possibly_leaked});
            let record = self.advance(
                &record,
                EnvironmentPhase::Destroyed,
                "abandoned",
                Some(detail),
            )?;
            crate::warn_unrecorded(
                "remove the environment directory",
                remove_environment_directory(&self.root, &env_id),
            );
            return Ok(record);
        }

        let (worktree, _export) = match self.destroy_source(&record) {
            Ok(found) => found,
            Err(reason) => {
                let detail = json!({"code": "snapshot_source_unavailable", "message": reason});
                self.store.set_error(&env_id, Some(&detail))?;
                return self
                    .advance(
                        &record,
                        EnvironmentPhase::DestroyFailed,
                        "destroy failed",
                        Some(detail),
                    )
                    .and_then(|_| {
                        Err(LifecycleError::Io(format!(
                            "{env_id}: cannot destroy without its source: {reason}"
                        )))
                    });
            }
        };
        let receipts: BTreeMap<String, Value> = components
            .iter()
            .filter_map(|c| c.receipt.clone().map(|r| (c.component.clone(), r)))
            .collect();
        let bindings = bindings_from(
            read_grant(&self.root, &env_id, RESERVATION_GRANT).as_ref(),
            &worktree,
            receipts,
        );
        for component in snapshot.components.iter().rev() {
            let stored = components.iter().find(|c| c.component == component.name);
            let identity: Option<ComponentIdentity> = stored
                .and_then(|c| c.identity.clone())
                .and_then(|v| serde_json::from_value(v).ok());
            let ctx = self.context(&snapshot, component, &bindings, 1);
            if let Err(error) = driver_for(component.runtime).destroy(&ctx, identity.as_ref()) {
                let detail = super::super::logs::with_log(
                    json!({
                        "code": error.code(),
                        "component": component.name,
                        "message": error.to_string(),
                    }),
                    error.log_run(),
                );
                self.store.set_error(&env_id, Some(&detail))?;
                let current = self
                    .store
                    .get(&env_id)?
                    .ok_or_else(|| StoreError::NotFound(env_id.clone()))?;
                self.advance(
                    &current,
                    EnvironmentPhase::DestroyFailed,
                    "destroy failed",
                    Some(detail),
                )?;
                return Err(LifecycleError::Driver(error));
            }
        }
        self.release_all(&env_id)?;
        let current = self
            .store
            .get(&env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.clone()))?;
        let record = self.advance(&current, EnvironmentPhase::Destroyed, "destroyed", None)?;
        self.store.set_error(&env_id, None)?;
        crate::warn_unrecorded(
            "remove the environment directory",
            remove_environment_directory(&self.root, &env_id),
        );
        Ok(record)
    }
}
