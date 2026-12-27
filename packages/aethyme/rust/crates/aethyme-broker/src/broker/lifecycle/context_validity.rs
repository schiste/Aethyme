//! Whether a storage context is valid, and the locations derived from it.

use super::*;

impl BrokerStorageContext {
    pub(super) fn invalid(reason: impl Into<String>) -> Self {
        Self {
            capture_error: Some(reason.into()),
            ..Self::default()
        }
    }

    pub(super) fn ensure_valid(&self) -> Result<(), BrokerOpError> {
        match &self.capture_error {
            Some(reason) => Err(BrokerOpError::InvalidStorageContext {
                reason: reason.clone().into_boxed_str(),
            }),
            None => Ok(()),
        }
    }

    pub(crate) fn gate_storage_locations(&self) -> crate::gates::GateStorageLocations {
        crate::gates::GateStorageLocations::Captured {
            host_resource_db_path: self.host_resource_db_path.clone(),
            host_cache_dir: self.host_cache_dir.clone(),
        }
    }

    pub(super) fn collaboration_root(
        &self,
    ) -> Option<crate::collaboration_state::CollaborationRoot> {
        if let Some(path) = &self.collaboration_state_dir {
            return Some(crate::collaboration_state::CollaborationRoot::at_path(path));
        }
        if self.host_state_dir_is_explicit {
            return self
                .host_state_dir
                .as_deref()
                .map(crate::collaboration_state::CollaborationRoot::under_host_state);
        }
        None
    }
}
