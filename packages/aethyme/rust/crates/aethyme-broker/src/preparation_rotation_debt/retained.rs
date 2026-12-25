//! A retained debt and the witness of a retired tree.

use super::*;

/// A durable debt record together with the inode of the exact sidecar file
/// that was opened without following links.
#[derive(Debug, Clone)]
pub(crate) struct RetainedRotationDebt {
    pub(crate) debt: RotationDebt,
    pub(super) marker: FileIdentity,
}

/// Exact in-tree witness that lets the pinned common deleter remove the
/// retired store while retaining the witness until the final unlink.
#[derive(Debug, Clone)]
pub(crate) struct RetiredTreeWitness {
    pub(super) component: String,
    pub(super) bytes: Vec<u8>,
    pub(super) directory: DirectoryIdentity,
}

impl RetiredTreeWitness {
    pub(crate) fn component(&self) -> io::Result<&str> {
        Ok(&self.component)
    }

    pub(crate) fn validate_bytes(&self, actual: &[u8]) -> io::Result<()> {
        if actual == self.bytes {
            Ok(())
        } else {
            Err(invalid_record(
                "retired cache witness does not match its debt",
            ))
        }
    }

    pub(crate) fn matches_pinned_identity(
        &self,
        device: u64,
        inode: u64,
        filesystem_identity: &[u8],
    ) -> io::Result<bool> {
        Ok(self.directory.device == device
            && self.directory.inode == inode
            && self.directory.filesystem_id == encode_hex(filesystem_identity))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FileIdentity {
    pub(super) device: u64,
    pub(super) inode: u64,
}
