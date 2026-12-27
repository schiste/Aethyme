//! Options a broker is opened with: worktrees and collaboration.

use super::*;

impl BrokerOpenOptions {
    /// Use this exact per-repository worktree root, without appending a
    /// repository key. Environment overrides keep their existing container
    /// semantics and are captured separately when the broker opens.
    pub fn with_worktree_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.worktree_root = Some(path.into());
        self
    }

    /// Use this exact collaboration-state root for the opened broker.
    pub fn with_collaboration_state(mut self, path: impl Into<PathBuf>) -> Self {
        self.collaboration_state_dir = Some(path.into());
        self
    }
}
