//! Access to the store and storage context.

use super::*;

impl Broker {
    pub(crate) fn storage_context(&self) -> &BrokerStorageContext {
        &self.storage_context
    }

    pub(crate) fn host_operation_database_path(&self) -> Result<PathBuf, BrokerOpError> {
        self.storage_context.ensure_valid()?;
        let path = self
            .host_operation_db_path
            .clone()
            .or_else(|| self.storage_context.host_operation_db_path.clone())
            .ok_or_else(|| crate::HostOperationError::StateDirectoryUnavailable)?;
        if !path.is_absolute() {
            return Err(BrokerOpError::InvalidStorageContext {
                reason: "host-operation database path must be absolute".into(),
            });
        }
        Ok(path)
    }

    pub fn store(&mut self) -> &mut BrokerStore {
        &mut self.store
    }

    pub(crate) fn store_ref(&self) -> &BrokerStore {
        &self.store
    }
}
