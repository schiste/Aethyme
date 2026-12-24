//! Starting the components of an environment.

use super::{
    CAPACITY_GRANT, Lifecycle, LifecycleError, RESERVATION_GRANT, UpOptions, bindings_from, now_ms,
    read_grant, write_grant,
};
use crate::environments::drivers::{ComponentIdentity, driver_for, wait_healthy};
use crate::environments::exec::Bindings;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord, StoreError};
use crate::managed_services::ManagedServicePhase;
use std::path::Path;
use std::time::Instant;

impl Lifecycle {
    pub(super) fn bring_up(
        &mut self,
        record: EnvironmentRecord,
        worktree: &Path,
        options: &UpOptions,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let snapshot = record.snapshot.clone();
        let env_id = record.env_id.clone();
        let instance = record.phase_generation as u64;
        // Reservation: namespace and ports, held until destroy is confirmed.
        let reservation = match read_grant(&self.root, &env_id, RESERVATION_GRANT) {
            Some(grant)
                if record.reservation_lease_id.as_deref()
                    == Some(grant.lease.lease_id.as_str()) =>
            {
                grant
            }
            _ => {
                let grant = self
                    .coordinator
                    .acquire(&snapshot.reservation_request(self.holder_pid, instance))?;
                write_grant(&self.root, &env_id, RESERVATION_GRANT, &grant)?;
                grant
            }
        };
        let capacity = match snapshot.capacity_request(self.holder_pid, instance) {
            Some(request) => {
                // A full `park_lru` pool parks idle victims first (#1215).
                self.make_room(&snapshot, now_ms())?;
                let grant = self
                    .coordinator
                    .acquire_with_wait(&request, options.wait, |_| {})?;
                write_grant(&self.root, &env_id, CAPACITY_GRANT, &grant)?;
                Some(grant)
            }
            None => None,
        };
        self.store.set_leases(
            &env_id,
            Some(&reservation.lease.lease_id),
            capacity.as_ref().map(|g| g.lease.lease_id.as_str()),
        )?;
        let bindings = bindings_from(Some(&reservation), worktree, self.receipts(&env_id)?);
        if record.namespace.is_none() && !bindings.namespace.is_empty() {
            self.store.set_namespace(&env_id, &bindings.namespace)?;
        }
        let record = self
            .store
            .get(&env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.clone()))?;
        self.advance(&record, EnvironmentPhase::Provisioning, "up", None)?;

        // Provision in dependency order. A crash between a provision and its
        // receipt is replayed with an incremented attempt; hooks must be
        // idempotent and can see the replay.
        let mut provisioned: Vec<String> = Vec::new();
        // Present (even empty) means prune can tell what this one uses.
        self.record_cache_uses(&env_id, Vec::new());
        let mut receipts = bindings.receipts.clone();
        if let Err(error) = self.provision_missing(
            &env_id,
            &snapshot,
            &bindings,
            &mut provisioned,
            &mut receipts,
        )? {
            return self.fail_provision(
                &env_id,
                &snapshot,
                worktree,
                &provisioned,
                &receipts,
                error,
            );
        }
        let record = self
            .store
            .get(&env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.clone()))?;
        let record = self.advance(&record, EnvironmentPhase::Starting, "start", None)?;
        let bindings = Bindings {
            receipts: receipts.clone(),
            ..bindings
        };
        let mut started: Vec<(String, ComponentIdentity)> = Vec::new();
        for component in &snapshot.components {
            self.prepare_start(&env_id, &snapshot, &bindings, component)?;
            let ctx = self.context(&snapshot, component, &bindings, 1);
            let driver = driver_for(component.runtime);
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
                    return self.fail_start(
                        &record,
                        &snapshot,
                        &bindings,
                        started,
                        &component.name,
                        error,
                    );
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
                return self.fail_start(
                    &record,
                    &snapshot,
                    &bindings,
                    started,
                    &component.name,
                    error,
                );
            }
        }
        let record = self.advance(&record, EnvironmentPhase::Active, "healthy", None)?;
        self.store.set_error(&env_id, None)?;
        self.store.record_activity(&env_id, now_ms())?;
        Ok(self.store.get(&env_id)?.unwrap_or(record))
    }
}
