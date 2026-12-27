//! Whether the pinned root is still the one opened.

use super::*;

impl PinnedTreeRemoval {
    pub(super) fn ensure_root_binding(&self) -> io::Result<()> {
        ensure_named_directory(self.parent.as_raw_fd(), &self.name, self.object_identity)
    }
}
