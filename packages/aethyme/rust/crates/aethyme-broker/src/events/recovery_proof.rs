//! The proof that allows finish cleanup recovery.

use super::*;

/// Immutable identity captured before `finish` begins physical cleanup. A
/// later retry may use it only when the same registered checkout is still
/// present and its remaining dirt is exclusively unstaged tracked deletions.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinishCleanupRecoveryProof {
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
    pub(crate) branch_ref: String,
    pub(crate) head: String,
    pub(crate) branch_tip: String,
    /// Spawn-time root marker digest. Legacy proofs deserialize as `None` and
    /// cannot authorize resuming physical cleanup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) root_generation_sha256: Option<String>,
    /// Ignored directory roots that cleanup classified as disposable before
    /// Git began removing this checkout. A later orphan retry may remove
    /// entries beneath these exact prefixes; it must preserve newly appeared
    /// ignored files and directories elsewhere.
    #[serde(default)]
    pub(crate) disposable_ignored_root_prefixes: Vec<String>,
    /// Volume UUIDs of the four objects, captured with the devices where the
    /// platform reports them (macOS). Absent on proofs saved before 0.8.96
    /// and on platforms without a stable volume identifier; those keep the
    /// exact device comparison or the Git-registration re-proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) volume_uuids: Option<SpawnedWorktreeVolumeUuids>,
    /// The ownership re-proof that validated this proof against today's
    /// checkout, when its devices no longer matched exactly. Never stored.
    #[serde(skip)]
    pub(crate) ownership_reproof: Option<&'static str>,
}

impl FinishCleanupRecoveryProof {
    /// This proof's four objects as a spawn witness, so it is compared by the
    /// same rule ([`SpawnedWorktreeInstanceWitness::compare_checkout_identity`]).
    pub(crate) fn instance_witness(&self) -> SpawnedWorktreeInstanceWitness {
        SpawnedWorktreeInstanceWitness {
            schema_version: if self.volume_uuids.is_some() { 3 } else { 2 },
            worktree_path: self.worktree_path.clone(),
            worktree_device: self.worktree_device,
            worktree_inode: self.worktree_inode,
            git_pointer_device: self.git_pointer_device,
            git_pointer_inode: self.git_pointer_inode,
            git_admin_path: self.git_admin_path.clone(),
            git_admin_device: self.git_admin_device,
            git_admin_inode: self.git_admin_inode,
            git_common_path: self.git_common_path.clone(),
            git_common_device: self.git_common_device,
            git_common_inode: self.git_common_inode,
            root_generation_sha256: self.root_generation_sha256.clone(),
            volume_uuids: self.volume_uuids.clone(),
        }
    }

    /// Whether `fresh`, built from today's checkout, equals this stored proof
    /// on every field except the device numbers and volume UUIDs, which
    /// [`SpawnedWorktreeInstanceWitness::compare_checkout_identity`] judges.
    pub(crate) fn equal_apart_from_volume_identity(&self, fresh: &Self) -> bool {
        let mut rebased = fresh.clone();
        rebased.worktree_device = self.worktree_device;
        rebased.git_pointer_device = self.git_pointer_device;
        rebased.git_admin_device = self.git_admin_device;
        rebased.git_common_device = self.git_common_device;
        rebased.volume_uuids = self.volume_uuids.clone();
        rebased.ownership_reproof = self.ownership_reproof;
        rebased == *self
    }

    /// A finish intent may use only the generation captured at spawn. The
    /// current checkout's metadata and root marker alone cannot reconstruct
    /// ownership after a path has been replaced.
    pub(crate) fn matches_spawned_instance(
        &self,
        witness: &SpawnedWorktreeInstanceWitness,
    ) -> bool {
        self.schema_version == 3
            && witness.is_supported()
            && self.worktree_path == witness.worktree_path
            && self.worktree_device == witness.worktree_device
            && self.worktree_inode == witness.worktree_inode
            && self.git_pointer_device == witness.git_pointer_device
            && self.git_pointer_inode == witness.git_pointer_inode
            && self.git_admin_path == witness.git_admin_path
            && self.git_admin_device == witness.git_admin_device
            && self.git_admin_inode == witness.git_admin_inode
            && self.git_common_path == witness.git_common_path
            && self.git_common_device == witness.git_common_device
            && self.git_common_inode == witness.git_common_inode
            && self
                .root_generation_sha256
                .as_deref()
                .is_some_and(crate::root_generation::valid_digest)
            && self.root_generation_sha256.as_deref() == witness.root_generation_sha256.as_deref()
    }
}
