//! Guard metadata of a probed file.

use super::*;

impl GuardMetadata for ProbeMetadata {
    fn is_regular_file(&self) -> bool {
        u64::from(self.mode) & u64::from(libc::S_IFMT) == u64::from(libc::S_IFREG)
    }

    fn device_number(&self) -> u64 {
        self.device
    }

    fn inode_number(&self) -> u64 {
        self.inode
    }

    fn byte_len(&self) -> u64 {
        self.size
    }

    fn link_count(&self) -> u64 {
        self.links
    }

    fn owner_uid(&self) -> u32 {
        self.uid
    }

    fn permission_mode(&self) -> u32 {
        self.mode
    }
}
