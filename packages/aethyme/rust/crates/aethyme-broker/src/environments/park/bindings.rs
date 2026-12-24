//! The current record and its bindings.

use crate::environments::exec::Bindings;
use crate::environments::lifecycle::{
    Lifecycle, LifecycleError, RESERVATION_GRANT, bindings_from, read_grant,
};
use crate::environments::store::{EnvironmentRecord, StoreError};
use std::path::PathBuf;

impl Lifecycle {
    pub(super) fn current(&self, env_id: &str) -> Result<EnvironmentRecord, LifecycleError> {
        Ok(self
            .store
            .get(env_id)?
            .ok_or_else(|| StoreError::NotFound(env_id.into()))?)
    }

    pub(in crate::environments) fn bindings_for(
        &self,
        record: &EnvironmentRecord,
    ) -> Result<Bindings, LifecycleError> {
        let worktree = record
            .worktree_root
            .clone()
            .map(PathBuf::from)
            .unwrap_or_default();
        Ok(bindings_from(
            read_grant(&self.root, &record.env_id, RESERVATION_GRANT).as_ref(),
            &worktree,
            self.receipts(&record.env_id)?,
        ))
    }
}
