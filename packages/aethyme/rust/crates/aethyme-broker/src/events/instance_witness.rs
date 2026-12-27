//! The identity witness of a spawned worktree instance.

use super::*;

/// Filesystem identity tuple and root-generation digest captured by spawn.
/// Missing or changed identity cannot authorize unattended checkout removal.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpawnedWorktreeInstanceWitness {
    pub(crate) schema_version: u8,
    pub(crate) worktree_path: String,
    pub(crate) worktree_device: u64,
    pub(crate) worktree_inode: u64,
    pub(crate) git_pointer_device: u64,
    pub(crate) git_pointer_inode: u64,
    pub(crate) git_admin_path: String,
    pub(crate) git_admin_device: u64,
    pub(crate) git_admin_inode: u64,
    pub(crate) git_common_path: String,
    pub(crate) git_common_device: u64,
    pub(crate) git_common_inode: u64,
    /// Digest of the random root xattr written exclusively during broker
    /// spawn. `None` is retained for legacy rows, which cannot authorize
    /// automatic removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) root_generation_sha256: Option<String>,
    /// Captured only at spawn. Schema 3 can recognize the same filesystem
    /// object after macOS assigns a new mount-scoped device number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) volume_uuids: Option<SpawnedWorktreeVolumeUuids>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpawnedWorktreeVolumeUuids {
    pub(crate) worktree: [u8; 16],
    pub(crate) git_pointer: [u8; 16],
    pub(crate) git_admin: [u8; 16],
    pub(crate) git_common: [u8; 16],
}

impl SpawnedWorktreeInstanceWitness {
    pub(crate) fn is_supported(&self) -> bool {
        let shape_valid = match (self.schema_version, &self.volume_uuids) {
            (2, None) => true,
            (3, Some(volumes)) => [
                volumes.worktree,
                volumes.git_pointer,
                volumes.git_admin,
                volumes.git_common,
            ]
            .iter()
            .all(|uuid| uuid.iter().any(|byte| *byte != 0)),
            _ => false,
        };
        shape_valid
            && self
                .root_generation_sha256
                .as_deref()
                .is_some_and(crate::root_generation::valid_digest)
    }

    pub(super) fn same_object(
        saved_device: u64,
        saved_inode: u64,
        saved_uuid: Option<[u8; 16]>,
        current_device: u64,
        current_inode: u64,
        current_uuid: Option<[u8; 16]>,
    ) -> bool {
        saved_inode == current_inode
            && match (saved_uuid, current_uuid) {
                (Some(saved), Some(current)) => saved == current,
                (None, _) => saved_device == current_device,
                _ => false,
            }
    }

    pub(crate) fn same_git_common(&self, current: &Self) -> bool {
        self.is_supported()
            && current.is_supported()
            && self.git_common_path == current.git_common_path
            && Self::same_object(
                self.git_common_device,
                self.git_common_inode,
                self.volume_uuids.as_ref().map(|v| v.git_common),
                current.git_common_device,
                current.git_common_inode,
                current.volume_uuids.as_ref().map(|v| v.git_common),
            )
    }

    /// Compare persisted spawn authority with a fresh observation. Legacy
    /// witnesses retain their exact device checks; never infer a missing UUID.
    /// Snapshot equality elsewhere intentionally remains byte-for-byte strict.
    pub(crate) fn matches_current_instance(&self, current: &Self) -> bool {
        self.worktree_path == current.worktree_path
            && self.git_admin_path == current.git_admin_path
            && self.root_generation_sha256 == current.root_generation_sha256
            && self.same_checkout_objects(current)
    }
}
