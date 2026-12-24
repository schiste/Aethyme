//! Shared records and bringing one up.

use super::{
    alias_host, default_branch_file, io, resolve_ref, serving_pointer_snapshot,
    shared_operation_key,
};
use crate::environments::compile::EnvironmentOwner;
use crate::environments::lifecycle::{Lifecycle, LifecycleError, UpOptions};
use crate::environments::spec::HostEnvironmentsFile;
use crate::environments::store::{EnvironmentPhase, EnvironmentRecord};
use std::io::{self};
use std::path::Path;
use std::time::Duration;

impl Lifecycle {
    /// Destroy a slot that is not serving, if it holds anything.
    pub(super) fn retire_slot(&mut self, env_id: &str) {
        if let Ok(Some(record)) = self.store.get(env_id)
            && record.phase != EnvironmentPhase::Destroyed
        {
            crate::warn_unrecorded("retire a shared environment slot", self.down(env_id, None));
        }
    }

    /// The shared environment's record, if it has been created.
    pub fn shared_record(
        &self,
        main_root: &Path,
        repository: &str,
        name: &str,
    ) -> Result<Option<EnvironmentRecord>, LifecycleError> {
        let file = default_branch_file(main_root)
            .ok_or_else(|| io("the default branch has no environments file"))?;
        let spec = Self::shared_spec(&file, name)?;
        Ok(self.store.get(&self.serving_env_id(repository, &spec))?)
    }

    /// Make sure the shared environment exists and is up: create it at its
    /// ref's current commit, or wake it.
    pub fn shared_up(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
        host: &HostEnvironmentsFile,
        wait: Duration,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let key = shared_operation_key(repository, name);
        self.exclusive(repository, &key, Duration::from_secs(5), |this| {
            let result = this.shared_up_locked(main_root, repository, name, host, wait);
            this.sweep_exports(repository, name);
            result
        })
        .unwrap_or_else(|| Err(io(format!("shared environment {name:?} is busy; retry"))))
    }

    pub(super) fn shared_up_locked(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
        host: &HostEnvironmentsFile,
        wait: Duration,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let file = default_branch_file(main_root)
            .ok_or_else(|| io("the default branch has no environments file"))?;
        let spec = Self::shared_spec(&file, name)?;
        let sha = resolve_ref(main_root, &spec.reference).map_err(io)?;
        let owner = self.serving_owner(repository, &spec);
        let (snapshot, export) =
            self.shared_snapshot(main_root, repository, name, &sha, host, &owner)?;
        let record = match self.store.get(&snapshot.env_id)? {
            Some(record) if record.phase.retains_worktree() => match record.phase {
                EnvironmentPhase::Parked => self.wake(&record.env_id, wait)?,
                _ => record,
            },
            _ => self.up(
                &snapshot,
                &export,
                Some(main_root),
                None,
                &UpOptions {
                    wait,
                    reconfigure: false,
                    recreate: Vec::new(),
                },
            )?,
        };
        let alias = alias_host(repository, name, &record.snapshot.route_domain);
        self.set_alias(&record.env_id, Some(&alias))?;
        if record.phase == EnvironmentPhase::Active {
            let EnvironmentOwner::Ref { name: owner } = &record.owner else {
                return Err(io("not a shared environment"));
            };
            let pointer =
                serving_pointer_snapshot(&self.root, repository, name, Some(owner)).map_err(io)?;
            let already_selected = pointer.exists() && pointer.owner() == Some(owner.as_str());
            drop(pointer);
            if !already_selected {
                self.set_serving(repository, name, owner)?;
            }
        }
        Ok(record)
    }
}
