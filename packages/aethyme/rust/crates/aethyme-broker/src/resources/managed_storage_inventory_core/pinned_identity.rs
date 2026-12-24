//! The identity of a pinned root.

use super::*;

impl PinnedManagedStorageRoot {
    pub(in crate::resources) fn parent_identity(&self) -> (u64, u64) {
        (self.parent_device, self.parent_inode)
    }

    pub(in crate::resources) fn root_identity(&self) -> &str {
        &self.identity
    }

    pub(in crate::resources) fn filesystem_id(&self) -> &str {
        &self.filesystem_id
    }
}
