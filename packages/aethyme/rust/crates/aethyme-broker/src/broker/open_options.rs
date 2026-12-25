//! Options a broker is opened with: its host directories.

use super::*;

/// Storage locations selected before broker startup maintenance runs.
///
/// These options let embedded callers isolate a broker's host-scoped state
/// without changing process-wide environment variables. They are applied
/// before recovery, reconciliation, and GC maintenance; the older `with_*`
/// builders remain useful for configuring operations on an already-open
/// broker, but cannot affect work already done during open.
#[derive(Debug, Clone, Default)]
pub struct BrokerOpenOptions {
    pub(crate) host_state_dir: Option<PathBuf>,
    pub(crate) host_cache_dir: Option<PathBuf>,
    pub(crate) preparation_cache_root: Option<PathBuf>,
    pub(crate) host_operation_db_path: Option<PathBuf>,
    pub(crate) worktree_root: Option<PathBuf>,
    pub(crate) collaboration_state_dir: Option<PathBuf>,
}

impl BrokerOpenOptions {
    /// Use a private host-state directory. Its `host-resources.db` file also
    /// coordinates preparation-cache reclamation and gate-cache liveness.
    pub fn with_host_state_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.host_state_dir = Some(path.into());
        self
    }

    /// Use a private host-cache directory for managed gate caches.
    pub fn with_host_cache_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.host_cache_dir = Some(path.into());
        self
    }

    /// Use a pre-existing, empty preparation-cache root separate from host state.
    ///
    /// The path must be absolute and identify a real directory owned by this
    /// user. A normal writable open initializes a durable marker and a
    /// nonce-scoped child directory for a fresh staged or already-bound
    /// repository. Legacy-unbound opens leave the selected root untouched until
    /// an operator applies a reviewed worktree-root binding; restricted
    /// compatibility-backfill opens also leave unbound repositories untouched.
    /// Capture and read-only planning do not create the marker or child
    /// directory. The broker refuses cache writes or reclamation if the root is
    /// replaced or its marker changes. Existing caches are not moved or deleted
    /// by selecting this root.
    pub fn with_preparation_cache_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.preparation_cache_root = Some(path.into());
        self
    }

    /// Override the host-operation database used by this broker.
    pub fn with_host_operation_database(mut self, path: impl Into<PathBuf>) -> Self {
        self.host_operation_db_path = Some(path.into());
        self
    }
}
