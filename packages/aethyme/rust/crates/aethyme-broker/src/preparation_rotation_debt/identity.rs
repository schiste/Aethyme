//! The identity of a directory and its encoding.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct DirectoryIdentity {
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) filesystem_id: String,
}

impl DirectoryIdentity {
    pub(crate) fn capture(path: &Path) -> io::Result<Self> {
        let directory = open_directory(path)?;
        identity_for_directory(&directory)
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(|error| {
            invalid_record(&format!("could not encode cache-root identity: {error}"))
        })
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        if !is_hex(&self.filesystem_id, 2, 128) || !self.filesystem_id.len().is_multiple_of(2) {
            return Err(invalid_record("filesystem identity is malformed"));
        }
        Ok(())
    }

    /// Same inode on the same filesystem (see [`Self::same_filesystem`]).
    pub(super) fn same_directory(&self, other: &Self) -> bool {
        self.inode == other.inode && self.same_filesystem(other)
    }
}
