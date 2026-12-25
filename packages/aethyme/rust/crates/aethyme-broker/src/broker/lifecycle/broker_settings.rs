//! Builder-style settings of an open broker.

use super::*;

impl Broker {
    /// Override the per-user host-operation database.
    ///
    /// Production callers should use the platform default. This hook lets
    /// embedders and tests isolate host coordination without mutating process
    /// environment variables shared by concurrent threads.
    #[doc(hidden)]
    pub fn with_host_operation_database(mut self, path: impl Into<PathBuf>) -> Self {
        self.host_operation_db_path = Some(
            self.storage_context
                .anchor_override_path("host-operation database", path.into()),
        );
        self
    }

    /// Override the exact broker worktree root.
    ///
    /// Production callers should use host-state placement. Tests and
    /// constrained embedders can inject an isolated root without changing
    /// process-wide environment variables.
    #[doc(hidden)]
    pub fn with_worktree_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.worktree_root_override = Some(
            self.storage_context
                .anchor_override_path("worktree root", path.into()),
        );
        self
    }

    /// Select an exact executable implementing Aethyme's private supervisor protocols.
    ///
    /// CLI callers use their current executable by default. Library embedders
    /// using generic guarded exec must either forward
    /// [`crate::agent_supervisor::dispatch`] before ordinary argument parsing
    /// (it dispatches both inline-exec and agent protocols), or supply a
    /// compatible Aethyme executable here. No PATH search or installed-runtime
    /// fallback is used. The path is anchored and validated now, and revalidated
    /// before allocation.
    pub fn with_agent_supervisor_executable(
        mut self,
        path: impl AsRef<Path>,
    ) -> Result<Self, BrokerOpError> {
        self.agent_supervisor_executable = Some(
            crate::agent_supervisor::resolve_executable(Some(path.as_ref())).map_err(|source| {
                BrokerOpError::Spawn {
                    command: "agent supervisor executable".into(),
                    source,
                }
            })?,
        );
        Ok(self)
    }

    /// Keep collaboration state under `host_state` instead of the host state
    /// directory, so a test never touches the real one.
    #[doc(hidden)]
    pub fn with_collaboration_state(mut self, host_state: impl Into<PathBuf>) -> Self {
        self.collaboration_state_override = Some(
            self.storage_context
                .anchor_override_path("collaboration state directory", host_state.into()),
        );
        self
    }
}
