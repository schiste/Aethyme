//! Whether two identities name the same filesystem or inode.

use super::*;

impl DirectoryIdentity {
    /// Equal device number and filesystem ID, or two filesystem keys a
    /// rotation recovery in progress on this thread proved to name the live
    /// volume (see [`RenumberedVolume`]). Outside such a recovery this is the
    /// exact comparison.
    pub(crate) fn same_filesystem(&self, other: &Self) -> bool {
        (self.device == other.device && self.filesystem_id == other.filesystem_id)
            || VOLUME_PROOF.with(|proof| {
                proof
                    .borrow()
                    .renumbered
                    .as_ref()
                    .is_some_and(|volume| volume.equates(self, other))
            })
    }

    pub(super) fn filesystem_key(&self) -> (u64, &str) {
        (self.device, &self.filesystem_id)
    }

    /// Device number and filesystem ID both come from the mount, and macOS
    /// renumbers a volume when it reconnects, so a saved identity can only
    /// keep naming a directory through its inode.
    pub(super) fn same_inode(&self, other: &Self) -> bool {
        self.inode == other.inode
    }
}
