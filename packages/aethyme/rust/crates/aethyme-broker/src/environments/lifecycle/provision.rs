//! Provisioning components that are missing.

use super::{Lifecycle, LifecycleError};
use crate::environments::compile::CompiledEnvironment;
use crate::environments::drivers::driver_for;
use crate::environments::exec::{Bindings, DriverError};
use crate::managed_services::ManagedServicePhase;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::Instant;

impl Lifecycle {
    /// Provision, in dependency order, every component of `snapshot` not
    /// provisioned yet. A driver failure is returned for the caller to roll
    /// back; `provisioned` and `receipts` say how far it got.
    pub(super) fn provision_missing(
        &mut self,
        env_id: &str,
        snapshot: &CompiledEnvironment,
        bindings: &Bindings,
        provisioned: &mut Vec<String>,
        receipts: &mut BTreeMap<String, Value>,
    ) -> Result<Result<(), DriverError>, LifecycleError> {
        for component in &snapshot.components {
            let previous = self
                .store
                .components(env_id)?
                .into_iter()
                .find(|c| c.component == component.name);
            // Provisioned already: created, or started at some point since.
            if previous.as_ref().is_some_and(|c| {
                matches!(
                    c.phase,
                    ManagedServicePhase::Created
                        | ManagedServicePhase::StartPending
                        | ManagedServicePhase::Running
                        | ManagedServicePhase::RemovalPending
                        | ManagedServicePhase::Removed
                        | ManagedServicePhase::Settled
                )
            }) {
                provisioned.push(component.name.clone());
                continue;
            }
            let replay = previous
                .as_ref()
                .is_some_and(|c| c.phase == ManagedServicePhase::CreatePending);
            self.component_to(
                env_id,
                &component.name,
                &[
                    ManagedServicePhase::AdmissionPending,
                    ManagedServicePhase::Admitted,
                    ManagedServicePhase::CreatePending,
                ],
                None,
                None,
            )?;
            let attempt = if replay { 2 } else { 1 };
            let mut current = Bindings {
                receipts: receipts.clone(),
                ..bindings.clone()
            };
            let driver = driver_for(component.runtime);
            let provision_started = Instant::now();
            // Template first (its id reaches provision), then the build from
            // the cache when its inputs are unchanged (#1219).
            let template = {
                let ctx = self.context(snapshot, component, &current, attempt);
                self.ensure_template(&ctx)
            };
            let outcome = match template {
                Err(error) => Err(error),
                Ok(template) => {
                    if let Some(id) = template {
                        current.template_ids.insert(component.name.clone(), id);
                    }
                    let ctx = self.context(snapshot, component, &current, attempt);
                    match self.cached_build(&ctx) {
                        Err(error) => Err(error),
                        Ok(()) => {
                            // Provision hooks can create external resources before failing or
                            // timing out. Include the attempted component in rollback.
                            provisioned.push(component.name.clone());
                            driver.provision(&ctx)
                        }
                    }
                }
            };
            self.record_timing(
                &snapshot.repository,
                &format!("provision.{}", component.name),
                env_id,
                provision_started,
                outcome.is_ok(),
            );
            match outcome {
                Ok(receipt) => {
                    if let Some(receipt) = &receipt {
                        // Durations the hook measured itself (#1239).
                        let metrics = if self.store.records_timings() {
                            super::super::budgets::hook_metrics(receipt)
                        } else {
                            Vec::new()
                        };
                        for (metric, seconds) in metrics {
                            crate::warn_unrecorded(
                                "record a hook-reported timing",
                                self.store.record_timing(
                                    &snapshot.repository,
                                    &metric,
                                    env_id,
                                    seconds,
                                    true,
                                ),
                            );
                        }
                        receipts.insert(component.name.clone(), receipt.clone());
                    }
                    self.component_to(
                        env_id,
                        &component.name,
                        &[ManagedServicePhase::Created],
                        None,
                        receipt.as_ref(),
                    )?;
                }
                Err(error) => return Ok(Err(error)),
            }
        }
        Ok(Ok(()))
    }
}
