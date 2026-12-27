//! Opening a broker bound to the owned storage.

use std::path::Path;

use super::TestStorage;
use crate::{Broker, BrokerOpError, BrokerOpenOptions};

impl TestStorage {
    pub(crate) fn options(&self) -> BrokerOpenOptions {
        let state = self.host_state_dir();
        BrokerOpenOptions::default()
            .with_host_state_dir(&state)
            .with_host_cache_dir(self.root.join("host-cache"))
            .with_host_operation_database(state.join("host-operations.db"))
            .with_worktree_root(self.worktree_root())
            .with_collaboration_state(self.root.join("collaboration"))
            .with_preparation_cache_root(self.root.join("preparation-cache"))
    }

    pub(crate) fn open(&self, repository: &Path) -> Result<Broker, BrokerOpError> {
        Broker::open_with_options(repository, self.options())
    }
}
