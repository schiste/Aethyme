//! Export, swap and settling steps of a redeploy.

use super::PHASE_SETTLE_WAIT;
use crate::environments::compile::CompiledEnvironment;
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord, StoreError};
use std::path::Path;
use std::time::Duration;

impl Lifecycle {
    /// Run every component's `build` in the new export, through the build
    /// cache exactly as `env up` does (#1219): a component that declares
    /// `cache_inputs` and an output restores an unchanged build instead of
    /// rebuilding it in every export (#1524).
    pub(super) fn build_export(
        &mut self,
        current: &EnvironmentRecord,
        snapshot: &CompiledEnvironment,
        export: &Path,
    ) -> Result<(), LifecycleError> {
        let mut bindings = self.bindings_for(current)?;
        bindings.worktree = export.to_path_buf();
        for component in &snapshot.components {
            if component.commands.build.is_some() {
                let ctx = self.context(snapshot, component, &bindings, 1);
                self.cached_build(&ctx)?;
            }
        }
        Ok(())
    }

    /// Record a successful redeploy and clear the error it supersedes
    /// (#1523). The cleared error stays in the history, on this note.
    pub(super) fn note_redeployed(
        &mut self,
        env_id: &str,
        previous: &EnvironmentRecord,
        mut detail: serde_json::Value,
    ) -> Result<(), LifecycleError> {
        let superseded = self
            .store
            .get(env_id)?
            .and_then(|record| record.last_error)
            .or_else(|| previous.last_error.clone());
        if let (Some(error), Some(object)) = (superseded, detail.as_object_mut()) {
            object.insert("resolved_error".into(), error);
        }
        self.store.set_error(env_id, None)?;
        self.store
            .note(env_id, "redeployed", &self.actor, Some(&detail))?;
        Ok(())
    }

    /// Swap `snapshot` into a stopped environment, parking it first if it
    /// serves. Returns whether it was serving (and must be woken). A phase in
    /// flux (a wake or park already under way) is waited out rather than
    /// failing the redeploy, and a swap that still loses a race is retried
    /// once from the phase it lost to (#1524).
    pub(super) fn swap_in(
        &mut self,
        env_id: &str,
        snapshot: &CompiledEnvironment,
        export: &Path,
    ) -> Result<bool, LifecycleError> {
        let mut was_active = false;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let phase = self.settled_phase(env_id, PHASE_SETTLE_WAIT)?;
            if phase == EnvironmentPhase::Active {
                self.park(env_id, "redeploy")?;
                was_active = true;
            }
            // Hold: from here until the wake succeeds, the proxy holds
            // requests to this environment's routes instead of failing them.
            match self.store.replace_snapshot(env_id, snapshot, export) {
                Ok(_) => return Ok(was_active),
                Err(StoreError::IllegalTransition { .. }) if attempt < 2 => continue,
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// The environment's phase once no transition is under way, waiting up to
    /// `wait` for one to finish.
    fn settled_phase(
        &self,
        env_id: &str,
        wait: Duration,
    ) -> Result<EnvironmentPhase, LifecycleError> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            let phase = self
                .store
                .get(env_id)?
                .ok_or_else(|| StoreError::NotFound(env_id.to_string()))?
                .phase;
            let in_flux = matches!(
                phase,
                EnvironmentPhase::Starting
                    | EnvironmentPhase::Stopping
                    | EnvironmentPhase::Waking
                    | EnvironmentPhase::Provisioning
            );
            if !in_flux || std::time::Instant::now() >= deadline {
                return Ok(phase);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
