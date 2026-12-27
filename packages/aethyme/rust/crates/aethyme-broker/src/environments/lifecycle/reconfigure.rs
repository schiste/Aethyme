//! Reconfiguring a running environment.

use super::{Lifecycle, LifecycleError, Reconfigure, UpOptions, holds_data};
use crate::environments::compile::{CompiledComponent, CompiledEnvironment};
use crate::environments::drivers::{ComponentIdentity, driver_for};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord, StoreError};
use serde_json::json;
use std::path::Path;

impl Lifecycle {
    /// Move a running or parked environment to `snapshot` (E20). With the
    /// same reservation it is reconfigured in place: parked, its changed and
    /// removed components destroyed, the snapshot swapped, added and changed
    /// components provisioned, then woken; unchanged components keep their
    /// provisioned data and receipts. Otherwise it is destroyed and
    /// recreated. Either way, destroying a component that holds data needs
    /// it named in `--recreate`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reconfigure_locked(
        &mut self,
        record: EnvironmentRecord,
        snapshot: &CompiledEnvironment,
        worktree: &Path,
        main_root: Option<&Path>,
        session_id: Option<i64>,
        options: &UpOptions,
        plan: &Reconfigure,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let env_id = record.env_id.clone();
        let old = record.snapshot.clone();
        let in_place = plan.same_reservation
            && matches!(
                record.phase,
                EnvironmentPhase::Active | EnvironmentPhase::Parked
            );
        let destroyed: Vec<&CompiledComponent> = old
            .components
            .iter()
            .filter(|c| {
                !in_place || plan.changed.contains(&c.name) || plan.removed.contains(&c.name)
            })
            .collect();
        // A planned environment never provisioned anything.
        let unconfirmed: Vec<String> = destroyed
            .iter()
            .filter(|c| record.phase != EnvironmentPhase::Planned && holds_data(c))
            .filter(|c| !options.recreate.contains(&c.name))
            .map(|c| c.name.clone())
            .collect();
        if !unconfirmed.is_empty() {
            return Err(LifecycleError::RecreateRequired {
                env_id,
                components: unconfirmed,
            });
        }
        if !in_place {
            self.down_locked(&env_id, None)?;
            self.store.register(snapshot, Some(worktree), session_id)?;
            let record = self.up_locked(snapshot, worktree, main_root, session_id, options)?;
            self.store.note(
                &env_id,
                "reconfigured",
                &self.actor,
                Some(&json!({"strategy": "recreate"})),
            )?;
            return Ok(record);
        }
        if record.phase == EnvironmentPhase::Active {
            self.park_locked(&env_id, "reconfigure")?;
        }
        let parked = self
            .store
            .get(&env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.clone()))?;
        let bindings = self.bindings_for(&parked)?;
        let components = self.store.components(&env_id)?;
        for component in destroyed.iter().rev() {
            let identity: Option<ComponentIdentity> = components
                .iter()
                .find(|c| c.component == component.name)
                .and_then(|c| c.identity.clone())
                .and_then(|v| serde_json::from_value(v).ok());
            let ctx = self.context(&old, component, &bindings, 1);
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
                return Err(error.into());
            }
            self.store.reset_component(&env_id, &component.name)?;
        }
        let swapped = self.store.replace_snapshot(&env_id, snapshot, worktree)?;
        let bindings = self.bindings_for(&swapped)?;
        let mut provisioned = Vec::new();
        let mut receipts = bindings.receipts.clone();
        if let Err(error) = self.provision_missing(
            &env_id,
            snapshot,
            &bindings,
            &mut provisioned,
            &mut receipts,
        )? {
            let detail = super::super::logs::with_log(
                json!({
                    "code": error.code(),
                    "message": error.to_string(),
                    "provisioned": provisioned,
                }),
                error.log_run(),
            );
            self.store.set_error(&env_id, Some(&detail))?;
            return Err(error.into());
        }
        self.store.note(
            &env_id,
            "reconfigured",
            &self.actor,
            Some(&json!({
                "strategy": "in_place",
                "kept": plan.kept,
                "recreated": plan.changed,
                "removed": plan.removed,
                "added": plan.added,
            })),
        )?;
        self.wake_locked(&env_id, options.wait)
    }
}
