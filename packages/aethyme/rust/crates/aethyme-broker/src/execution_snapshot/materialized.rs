//! The materialized inputs of a snapshot.

use super::*;

/// An owned, fresh input generation. Host permissions are defense in depth;
/// the workload must still receive enforced read-only mounts in #671.
#[derive(Debug)]
pub struct MaterializedInputs {
    pub(super) workspace: tempfile::TempDir,
    pub(super) snapshot: ExecutionSnapshot,
}

impl MaterializedInputs {
    pub fn snapshot(&self) -> &ExecutionSnapshot {
        &self.snapshot
    }

    pub fn root(&self) -> &Path {
        self.workspace.path()
    }

    pub fn source_dir(&self) -> PathBuf {
        self.root().join("source")
    }

    pub fn harness_dir(&self) -> PathBuf {
        self.root().join("harness")
    }
}
