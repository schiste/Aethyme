//! Where each storage domain lives under the owned directory.

use std::path::{Path, PathBuf};

use super::TestStorage;

impl TestStorage {
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn host_state_dir(&self) -> PathBuf {
        self.root.join("host-state")
    }

    pub(crate) fn worktree_root(&self) -> PathBuf {
        self.root.join("worktrees")
    }
}
