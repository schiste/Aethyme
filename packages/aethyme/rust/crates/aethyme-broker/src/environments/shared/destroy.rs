//! Destroying a shared environment.

use super::{default_branch_file, io, other_slot, shared_operation_key};
use crate::environments::compile::EnvironmentOwner;
use crate::environments::lifecycle::{Lifecycle, LifecycleError};
use crate::environments::store::{EnvironmentRecord, StoreError};
use std::io::{self};
use std::path::Path;
use std::time::Duration;

impl Lifecycle {
    /// Destroy a shared environment explicitly.
    pub fn shared_destroy(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let key = shared_operation_key(repository, name);
        self.exclusive(repository, &key, Duration::from_secs(5), |this| {
            let result = this.shared_destroy_locked(main_root, repository, name);
            this.sweep_exports(repository, name);
            result
        })
        .unwrap_or_else(|| Err(io(format!("shared environment {name:?} is busy; retry"))))
    }

    fn shared_destroy_locked(
        &mut self,
        main_root: &Path,
        repository: &str,
        name: &str,
    ) -> Result<EnvironmentRecord, LifecycleError> {
        let file = default_branch_file(main_root)
            .ok_or_else(|| io("the default branch has no environments file"))?;
        let spec = Self::shared_spec(&file, name)?;
        let record = self
            .shared_record(main_root, repository, name)?
            .ok_or_else(|| StoreError::NotFound(format!("shared environment {name}")))?;
        let EnvironmentOwner::Ref { name: owner } = &record.owner else {
            return Err(io("not a shared environment"));
        };
        let idle = super::super::compile::environment_id(
            repository,
            &EnvironmentOwner::Ref {
                name: other_slot(owner),
            },
            &spec.profile,
        );
        self.retire_slot(&idle);
        self.down(&record.env_id, None)
    }
}
