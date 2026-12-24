//! What a phase holds on to.

use super::{ENVIRONMENTS_DB, EnvironmentPhase, StoreError};
use std::path::PathBuf;

impl EnvironmentPhase {
    /// Whether anything outside the store may exist for this environment.
    /// The worktree must not be removed while this is true (#1211).
    pub fn retains_worktree(self) -> bool {
        !matches!(self, Self::Planned | Self::Destroyed)
    }

    /// Whether the environment holds (or is acquiring) pool capacity.
    pub fn holds_capacity(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Active | Self::Stopping | Self::Waking
        )
    }

    /// Whether a host supervisor must be running for this phase to make
    /// progress or be watched.
    pub fn needs_supervisor(self) -> bool {
        matches!(
            self,
            Self::Provisioning
                | Self::Starting
                | Self::Active
                | Self::Stopping
                | Self::Waking
                | Self::Destroying
        )
    }
}

pub fn default_store_path() -> Result<PathBuf, StoreError> {
    crate::host_state::default_host_state_dir()
        .map(|directory| directory.join(ENVIRONMENTS_DB))
        .ok_or(StoreError::StateDirectoryUnavailable)
}
