//! Parking an environment.

use super::SETTLE;
use crate::environments::drivers::{ComponentIdentity, driver_for};
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use serde_json::json;
use std::time::Instant;

impl Lifecycle {
    /// Stop every component and return capacity to the pool. Idempotent.
    pub fn park(
        &mut self,
        env_id: &str,
        reason: &str,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let _operation = self.operation_lock(&record.env_id)?;
        let started = Instant::now();
        let result = self.park_locked(&record.env_id, reason);
        if record.phase == EnvironmentPhase::Active {
            self.record_timing(
                &record.repository,
                "park",
                &record.env_id,
                started,
                result.is_ok(),
            );
        }
        result
    }

    pub(in crate::environments) fn park_locked(
        &mut self,
        env_id: &str,
        reason: &str,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let env_id = record.env_id.clone();
        match record.phase {
            EnvironmentPhase::Parked => return Ok(record),
            EnvironmentPhase::Active => {}
            other => {
                return Err(LifecycleError::WrongPhase {
                    env_id,
                    phase: other.as_str(),
                    next: "only an active environment can be parked".into(),
                });
            }
        }
        let record = self.advance(&record, EnvironmentPhase::Stopping, reason, None)?;
        let snapshot = record.snapshot.clone();
        let bindings = self.bindings_for(&record)?;
        let components = self.store.components(&env_id)?;
        for component in snapshot.components.iter().rev() {
            let identity: Option<ComponentIdentity> = components
                .iter()
                .find(|c| c.component == component.name)
                .and_then(|c| c.identity.clone())
                .and_then(|v| serde_json::from_value(v).ok());
            let ctx = self.context(&snapshot, component, &bindings, 1);
            if let Some(identity) = &identity
                && let Err(error) = driver_for(component.runtime).stop(&ctx, identity)
            {
                // Not proven stopped: never release capacity for something
                // that may still be running.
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
                    "stop unproven",
                    Some(detail),
                )?;
                return Err(error.into());
            }
            self.component_to(&env_id, &component.name, &SETTLE, None, None)?;
        }
        self.release_capacity(&env_id)?;
        let current = self.current(&env_id)?;
        self.advance(&current, EnvironmentPhase::Parked, reason, None)
    }
}
