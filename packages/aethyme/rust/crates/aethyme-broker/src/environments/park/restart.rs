//! Restarting an environment.

use super::SETTLE;
use crate::environments::drivers::{ComponentIdentity, driver_for, wait_healthy};
use crate::environments::lifecycle::{Lifecycle, LifecycleError, now_ms};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord, StoreError};
use crate::managed_services::ManagedServicePhase;
use serde_json::json;

impl Lifecycle {
    /// Restart `component`, or every running component, in place (#1294).
    /// Returns the environment and the components restarted, in start order.
    pub fn restart(
        &mut self,
        env_id: &str,
        component: Option<&str>,
    ) -> Result<(EnvironmentRecord, Vec<String>), LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let _operation = self.operation_lock(&record.env_id)?;
        self.restart_locked(&record.env_id, component)
    }

    fn restart_locked(
        &mut self,
        env_id: &str,
        component: Option<&str>,
    ) -> Result<(EnvironmentRecord, Vec<String>), LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let env_id = record.env_id.clone();
        if record.phase != EnvironmentPhase::Active {
            return Err(LifecycleError::NotActive {
                env_id,
                phase: record.phase.as_str(),
            });
        }
        let snapshot = record.snapshot.clone();
        let states = self.store.components(&env_id)?;
        let identity_of = |name: &str| -> Option<ComponentIdentity> {
            states
                .iter()
                .find(|c| c.component == name)
                .and_then(|c| c.identity.clone())
                .and_then(|v| serde_json::from_value(v).ok())
        };
        let targets: Vec<_> = match component {
            Some(name) => {
                let Some(found) = snapshot.components.iter().find(|c| c.name == name) else {
                    return Err(StoreError::NotFound(format!("{env_id}/{name}")).into());
                };
                vec![found.clone()]
            }
            None => snapshot
                .components
                .iter()
                .filter(|c| {
                    states
                        .iter()
                        .any(|s| s.component == c.name && s.phase == ManagedServicePhase::Running)
                })
                .cloned()
                .collect(),
        };
        self.require_recorded_approval(&record, &targets)?;
        let bindings = self.bindings_for(&record)?;
        for component in targets.iter().rev() {
            let ctx = self.context(&snapshot, component, &bindings, 1);
            if let Some(identity) = identity_of(&component.name)
                && let Err(error) = driver_for(component.runtime).stop(&ctx, &identity)
            {
                // Not proven stopped: as for park, never start a second
                // instance beside one that may still run.
                let detail = super::super::logs::with_log(
                    json!({
                        "code": error.code(),
                        "component": component.name,
                        "message": error.to_string(),
                    }),
                    error.log_run(),
                );
                self.store.set_error(&env_id, Some(&detail))?;
                let current = self.current(&env_id)?;
                self.advance(
                    &current,
                    EnvironmentPhase::Quarantined,
                    "restart stop unproven",
                    Some(detail),
                )?;
                return Err(error.into());
            }
            self.component_to(&env_id, &component.name, &SETTLE, None, None)?;
        }
        for component in &targets {
            self.prepare_start(&env_id, &snapshot, &bindings, component)?;
            let ctx = self.context(&snapshot, component, &bindings, 1);
            let driver = driver_for(component.runtime);
            let outcome = match driver.start(&ctx) {
                Ok(identity) => {
                    let identity_json = serde_json::to_value(&identity)
                        .map_err(|e| LifecycleError::Io(e.to_string()))?;
                    self.component_to(
                        &env_id,
                        &component.name,
                        &[ManagedServicePhase::Running],
                        Some(&identity_json),
                        None,
                    )?;
                    wait_healthy(driver.as_ref(), &ctx, &identity)
                }
                Err(error) => Err(error),
            };
            if let Err(error) = outcome {
                let detail = super::super::logs::with_log(
                    json!({
                        "code": error.code(),
                        "component": component.name,
                        "message": error.to_string(),
                    }),
                    error.log_run(),
                );
                self.store.set_error(&env_id, Some(&detail))?;
                self.store
                    .note(&env_id, "restart failed", &self.actor, Some(&detail))?;
                return Err(error.into());
            }
        }
        let names: Vec<String> = targets.iter().map(|c| c.name.clone()).collect();
        self.store.set_error(&env_id, None)?;
        self.store.record_activity(&env_id, now_ms())?;
        self.store.note(
            &env_id,
            "restarted",
            &self.actor,
            Some(&json!({ "components": names })),
        )?;
        Ok((self.current(&env_id)?, names))
    }
}
