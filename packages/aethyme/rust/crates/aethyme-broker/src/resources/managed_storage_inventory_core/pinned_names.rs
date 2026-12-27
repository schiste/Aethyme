//! The names a pinned root was opened by.

use super::*;

impl PinnedManagedStorageRoot {
    pub(in crate::resources) fn parent(&self) -> &Path {
        &self.parent
    }

    pub(in crate::resources) fn leaf(&self) -> &std::ffi::OsStr {
        &self.leaf
    }

    pub(in crate::resources) fn materialization(&self) -> &str {
        &self.materialization
    }
}
