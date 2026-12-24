//! Guard metadata of a file read through the filesystem.

use super::*;

impl GuardMetadata for Metadata {
    fn is_regular_file(&self) -> bool {
        self.is_file()
    }

    fn device_number(&self) -> u64 {
        MetadataExt::dev(self)
    }

    fn inode_number(&self) -> u64 {
        MetadataExt::ino(self)
    }

    fn byte_len(&self) -> u64 {
        self.len()
    }

    fn link_count(&self) -> u64 {
        MetadataExt::nlink(self)
    }

    fn owner_uid(&self) -> u32 {
        MetadataExt::uid(self)
    }

    fn permission_mode(&self) -> u32 {
        MetadataExt::mode(self)
    }
}
