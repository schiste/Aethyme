//! Asking for approval at the lifecycle steps that run new commands.

use std::path::{Path, PathBuf};

use super::compile::{CompiledComponent, CompiledEnvironment, EnvironmentOwner};
use super::lifecycle::{Lifecycle, LifecycleError};
use super::store::{EnvironmentPhase, EnvironmentRecord};
use crate::broker::gate_trust::environment::{ApprovalRefusal, require};

impl Lifecycle {
    /// Refuse unless `components` may run. A shared environment runs from an
    /// export, so its repository's main checkout stands in for the checkout.
    pub(super) fn require_approval(
        &self,
        owner: Option<&EnvironmentOwner>,
        main_root: Option<&Path>,
        checkout: &Path,
        components: &[CompiledComponent],
    ) -> Result<(), ApprovalRefusal> {
        let checkout = match (owner, main_root) {
            (Some(EnvironmentOwner::Ref { .. }), Some(main_root)) => main_root,
            _ => checkout,
        };
        require(self.root.parent(), main_root, checkout, components)
    }

    /// Before `up` registers or changes anything. An environment already up
    /// with this snapshot starts nothing.
    pub(super) fn require_up_approval(
        &self,
        snapshot: &CompiledEnvironment,
        worktree: &Path,
        main_root: Option<&Path>,
    ) -> Result<(), LifecycleError> {
        let running = self.store.get(&snapshot.env_id)?.is_some_and(|record| {
            record.phase == EnvironmentPhase::Active && record.profile_digest == snapshot.digest
        });
        if !running {
            let owner = Some(&snapshot.owner);
            self.require_approval(owner, main_root, worktree, &snapshot.components)?;
        }
        Ok(())
    }

    /// Before starting `components` of a recorded environment again.
    pub(super) fn require_recorded_approval(
        &self,
        record: &EnvironmentRecord,
        components: &[CompiledComponent],
    ) -> Result<(), ApprovalRefusal> {
        let main_root = record.main_root.as_ref().map(PathBuf::from);
        let checkout = record.worktree_root.as_ref().map(PathBuf::from);
        let Some(checkout) = checkout.or_else(|| main_root.clone()) else {
            return Ok(());
        };
        let owner = Some(&record.owner);
        self.require_approval(owner, main_root.as_deref(), &checkout, components)
    }
}
