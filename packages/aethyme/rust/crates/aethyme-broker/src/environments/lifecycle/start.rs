//! Preparing a component start and handling failures.

use super::{Lifecycle, LifecycleError, RESERVATION_GRANT, bindings_from, read_grant};
use crate::environments::compile::CompiledEnvironment;
use crate::environments::drivers::{ComponentIdentity, driver_for};
use crate::environments::exec::{Bindings, DriverError, append_log};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord, StoreError};
use crate::managed_services::ManagedServicePhase;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

impl Lifecycle {
    /// Bring a component's record to `start_pending` from wherever an earlier
    /// run left it. A component still recorded as running from a crashed run
    /// is stopped first (only if its identity is proven), then a new instance
    /// starts.
    pub(in crate::environments) fn prepare_start(
        &mut self,
        env_id: &str,
        snapshot: &CompiledEnvironment,
        bindings: &Bindings,
        component: &super::super::compile::CompiledComponent,
    ) -> Result<(), LifecycleError> {
        let current = self
            .store
            .components(env_id)?
            .into_iter()
            .find(|c| c.component == component.name);
        let Some(current) = current else {
            return Err(StoreError::NotFound(format!("{env_id}/{}", component.name)).into());
        };
        use ManagedServicePhase::*;
        let path: &[ManagedServicePhase] = match current.phase {
            Created => &[StartPending],
            StartPending | Running => {
                if let Some(identity) = current
                    .identity
                    .clone()
                    .and_then(|v| serde_json::from_value::<ComponentIdentity>(v).ok())
                {
                    let ctx = self.context(snapshot, component, bindings, 1);
                    driver_for(component.runtime).stop(&ctx, &identity)?;
                }
                &[
                    RemovalPending,
                    Removed,
                    Settled,
                    Intent,
                    AdmissionPending,
                    Admitted,
                    CreatePending,
                    Created,
                    StartPending,
                ]
            }
            Settled => &[
                Intent,
                AdmissionPending,
                Admitted,
                CreatePending,
                Created,
                StartPending,
            ],
            RemovalPending | Removed => &[
                Removed,
                Settled,
                Intent,
                AdmissionPending,
                Admitted,
                CreatePending,
                Created,
                StartPending,
            ],
            Intent | AdmissionPending | Admitted | CreatePending => &[
                AdmissionPending,
                Admitted,
                CreatePending,
                Created,
                StartPending,
            ],
        };
        self.component_to(env_id, &component.name, path, None, None)
    }

    pub(super) fn fail_provision(
        &mut self,
        env_id: &str,
        snapshot: &CompiledEnvironment,
        worktree: &Path,
        provisioned: &[String],
        receipts: &BTreeMap<String, Value>,
        error: DriverError,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        // Roll back what was provisioned, newest first, so a failed `up`
        // never leaves a half-provisioned database behind.
        let bindings = bindings_from(
            read_grant(&self.root, env_id, RESERVATION_GRANT).as_ref(),
            worktree,
            receipts.clone(),
        );
        let mut rollback_errors = Vec::new();
        for name in provisioned.iter().rev() {
            let Some(component) = snapshot.components.iter().find(|c| &c.name == name) else {
                continue;
            };
            let ctx = self.context(snapshot, component, &bindings, 1);
            match driver_for(component.runtime).destroy(&ctx, None) {
                Ok(()) => self.store.reset_component(env_id, name)?,
                // Left `created`, so `env down` destroys it again later.
                Err(rollback) => rollback_errors.push(
                    json!({"component": name, "code": rollback.code(), "message": rollback.to_string()}),
                ),
            }
        }
        // A failed destroy may leave resources running; retain capacity until
        // a later down operation proves cleanup succeeded.
        if rollback_errors.is_empty() {
            self.release_capacity(env_id)?;
        }
        let detail = super::super::logs::with_log(
            json!({
                "code": error.code(),
                "message": error.to_string(),
                "rollback_errors": rollback_errors,
            }),
            error.log_run(),
        );
        self.store.set_error(env_id, Some(&detail))?;
        let record = self
            .store
            .get(env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.into()))?;
        self.advance(
            &record,
            EnvironmentPhase::Failed,
            "provision failed",
            Some(detail),
        )?;
        Err(LifecycleError::Driver(error))
    }

    pub(super) fn fail_start(
        &mut self,
        record: &EnvironmentRecord,
        snapshot: &CompiledEnvironment,
        bindings: &Bindings,
        started: Vec<(String, ComponentIdentity)>,
        failed: &str,
        error: DriverError,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        // Stop every component whose start returned an identity. Confirmed
        // stops can be settled; a failed stop keeps its exact identity and
        // running phase so `env down` can retry without losing ownership.
        let mut rollback_errors = Vec::new();
        for (name, identity) in started.iter().rev() {
            if let Some(component) = snapshot.components.iter().find(|c| &c.name == name) {
                let ctx = self.context(snapshot, component, bindings, 1);
                match driver_for(component.runtime).stop(&ctx, identity) {
                    Ok(()) => self.component_to(
                        &record.env_id,
                        name,
                        &[
                            ManagedServicePhase::RemovalPending,
                            ManagedServicePhase::Removed,
                            ManagedServicePhase::Settled,
                        ],
                        None,
                        None,
                    )?,
                    Err(stop) => {
                        append_log(
                            &ctx.log(),
                            &format!("[aethyme] rollback stop failed: {stop}\n"),
                        );
                        rollback_errors.push(json!({
                            "component": name,
                            "code": stop.code(),
                            "message": stop.to_string(),
                        }));
                    }
                }
            }
        }
        if !started.iter().any(|(name, _)| name == failed) {
            // The failing component never produced an identity; keep its
            // provisioned data but settle its start attempt for retry/down.
            self.component_to(
                &record.env_id,
                failed,
                &[
                    ManagedServicePhase::RemovalPending,
                    ManagedServicePhase::Removed,
                    ManagedServicePhase::Settled,
                ],
                None,
                None,
            )?;
        }
        if rollback_errors.is_empty() {
            self.release_capacity(&record.env_id)?;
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
        self.store.set_error(&record.env_id, Some(&detail))?;
        let current = self
            .store
            .get(&record.env_id)?
            .ok_or_else(|| StoreError::NotFound(record.env_id.clone()))?;
        self.advance(
            &current,
            EnvironmentPhase::Failed,
            "start failed",
            Some(detail),
        )?;
        Err(LifecycleError::Driver(error))
    }
}
