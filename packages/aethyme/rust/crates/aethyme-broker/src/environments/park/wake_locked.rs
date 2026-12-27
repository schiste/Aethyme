//! The wake steps run under the operation lock.

use super::SETTLE;
use crate::environments::drivers::{ComponentIdentity, driver_for, wait_healthy};
use crate::environments::exec::DriverError;
use crate::environments::lifecycle::{
    CAPACITY_GRANT, Lifecycle, LifecycleError, now_ms, write_grant,
};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use crate::managed_services::ManagedServicePhase;
use serde_json::json;
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener};
use std::time::{Duration, Instant};

impl Lifecycle {
    pub(in crate::environments) fn wake_locked(
        &mut self,
        env_id: &str,
        wait: Duration,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let record = self.store.resolve(env_id)?;
        let env_id = record.env_id.clone();
        match record.phase {
            EnvironmentPhase::Active => {
                self.store.record_activity(&env_id, now_ms())?;
                return Ok(record);
            }
            EnvironmentPhase::Parked => {}
            other => {
                return Err(LifecycleError::WrongPhase {
                    env_id,
                    phase: other.as_str(),
                    next: "only a parked environment can be woken".into(),
                });
            }
        }
        let snapshot = record.snapshot.clone();
        self.require_recorded_approval(&record, &snapshot.components)?;
        // Capacity first: a full pool leaves the environment parked with
        // nothing started. The request id is per acquisition.
        if let Some(request) =
            snapshot.capacity_request(self.holder_pid, record.phase_generation as u64)
        {
            self.make_room(&snapshot, now_ms())?;
            match self.coordinator.acquire_with_wait(&request, wait, |_| {}) {
                Ok(grant) => {
                    write_grant(&self.root, &env_id, CAPACITY_GRANT, &grant)?;
                    self.store.set_leases(
                        &env_id,
                        record.reservation_lease_id.as_deref(),
                        Some(&grant.lease.lease_id),
                    )?;
                }
                Err(error) => {
                    let detail = json!({"code": "capacity_timeout", "message": error.to_string()});
                    self.store.set_error(&env_id, Some(&detail))?;
                    return Err(error.into());
                }
            }
        }
        let record = self.advance(&record, EnvironmentPhase::Waking, "wake", None)?;
        let bindings = self.bindings_for(&record)?;
        let mut started: Vec<(String, ComponentIdentity)> = Vec::new();
        let mut failure: Option<(String, DriverError)> = None;
        for component in &snapshot.components {
            if let Some(port) = bindings.ports.get(&component.name)
                && TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, *port)).is_err()
            {
                failure = Some((
                    component.name.clone(),
                    DriverError::Unsupported(format!(
                        "port_in_use: port {port}, reserved for {}, was taken by another process while the environment was parked; run `aethyme env down {env_id}` then `aethyme env up` to reallocate",
                        component.name
                    )),
                ));
                break;
            }
            self.prepare_start(&env_id, &snapshot, &bindings, component)?;
            let ctx = self.context(&snapshot, component, &bindings, 1);
            let driver = driver_for(component.runtime);
            // A wake times each component like a cold up does (#1239), so a
            // slow start or health wait shows under its own metric.
            let start_started = Instant::now();
            let start = driver.start(&ctx);
            self.record_timing(
                &snapshot.repository,
                &format!("start.{}", component.name),
                &env_id,
                start_started,
                start.is_ok(),
            );
            let identity = match start {
                Ok(identity) => identity,
                Err(error) => {
                    failure = Some((component.name.clone(), error));
                    break;
                }
            };
            let identity_json =
                serde_json::to_value(&identity).map_err(|e| LifecycleError::Io(e.to_string()))?;
            self.component_to(
                &env_id,
                &component.name,
                &[ManagedServicePhase::Running],
                Some(&identity_json),
                None,
            )?;
            started.push((component.name.clone(), identity.clone()));
            let health_started = Instant::now();
            let health = wait_healthy(driver.as_ref(), &ctx, &identity);
            self.record_timing(
                &snapshot.repository,
                &format!("health.{}", component.name),
                &env_id,
                health_started,
                health.is_ok(),
            );
            if let Err(error) = health {
                failure = Some((component.name.clone(), error));
                break;
            }
        }
        let Some((failed, error)) = failure else {
            self.store.set_error(&env_id, None)?;
            self.store.record_activity(&env_id, now_ms())?;
            return self.advance(&record, EnvironmentPhase::Active, "healthy", None);
        };
        // Roll back each started component independently. A failed stop must
        // retain its identity and Running phase for a later `down` retry.
        let mut rollback_errors = Vec::new();
        for (name, identity) in started.iter().rev() {
            if let Some(component) = snapshot.components.iter().find(|c| &c.name == name) {
                let ctx = self.context(&snapshot, component, &bindings, 1);
                match driver_for(component.runtime).stop(&ctx, identity) {
                    Ok(()) => self.component_to(&env_id, name, &SETTLE, None, None)?,
                    Err(stop) => rollback_errors.push(json!({
                        "component": name,
                        "code": stop.code(),
                        "message": stop.to_string(),
                    })),
                }
            }
        }
        if !started.iter().any(|(name, _)| name == &failed) {
            self.component_to(&env_id, &failed, &SETTLE, None, None)?;
        }
        let rollback_failed = !rollback_errors.is_empty();
        if !rollback_failed {
            self.release_capacity(&env_id)?;
        }
        let detail = super::super::logs::with_log(
            json!({
                "code": error.code(),
                "component": failed,
                "message": error.to_string(),
                "rollback_errors": rollback_errors,
            }),
            error.log_run(),
        );
        self.store.set_error(&env_id, Some(&detail))?;
        let current = self.current(&env_id)?;
        let (phase, reason) = if !rollback_failed {
            (EnvironmentPhase::Parked, "wake failed")
        } else {
            (EnvironmentPhase::Quarantined, "wake rollback stop unproven")
        };
        self.advance(&current, phase, reason, Some(detail))?;
        Err(error.into())
    }
}
