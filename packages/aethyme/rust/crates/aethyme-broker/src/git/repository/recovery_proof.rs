//! Proving a half-removed checkout before cleanup finishes.

use super::*;

impl GitRepo {
    /// Capture the exact linked-worktree and Git-admin identities needed to
    /// recognize a finish removal that stopped after deleting tracked files.
    /// Unsupported platforms and ambiguous filesystem state return `None`,
    /// which disables interrupted cleanup recovery.
    pub(crate) fn finish_cleanup_recovery_proof(
        &self,
        _branch_ref: &str,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        #[cfg(unix)]
        {
            self.finish_cleanup_recovery_proof_unix(_branch_ref)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    #[cfg(unix)]
    fn finish_cleanup_recovery_proof_unix(
        &self,
        branch_ref: &str,
    ) -> Option<crate::events::FinishCleanupRecoveryProof> {
        let branch = branch_ref.strip_prefix("refs/heads/")?;
        if self.current_branch().ok()?.trim() != branch {
            return None;
        }
        let head = self.head_commit().ok()?;
        let branch_tip = self.resolve_ref(branch_ref)?;
        if head != branch_tip {
            return None;
        }
        let witness = self.spawned_worktree_instance_witness()?;

        Some(crate::events::FinishCleanupRecoveryProof {
            schema_version: 3,
            worktree_path: witness.worktree_path,
            worktree_device: witness.worktree_device,
            worktree_inode: witness.worktree_inode,
            git_pointer_device: witness.git_pointer_device,
            git_pointer_inode: witness.git_pointer_inode,
            git_admin_path: witness.git_admin_path,
            git_admin_device: witness.git_admin_device,
            git_admin_inode: witness.git_admin_inode,
            git_common_path: witness.git_common_path,
            git_common_device: witness.git_common_device,
            git_common_inode: witness.git_common_inode,
            branch_ref: branch_ref.to_string(),
            head,
            branch_tip,
            root_generation_sha256: witness.root_generation_sha256,
            disposable_ignored_root_prefixes: Vec::new(),
            volume_uuids: witness.volume_uuids,
            ownership_reproof: None,
        })
    }
}
