//! Entry points for applying a reviewed recovery plan.

use super::*;

impl Broker {
    pub(crate) fn apply_fresh_worktree_root_recovery(
        &mut self,
        confirmed_digest: &str,
    ) -> Result<(), BrokerOpError> {
        self.apply_fresh_worktree_root_recovery_with_checkpoint(confirmed_digest, |_, _| Ok(()))
    }

    pub(super) fn apply_fresh_worktree_root_recovery_with_checkpoint(
        &mut self,
        confirmed_digest: &str,
        checkpoint: impl FnMut(FreshRootRecoveryApplyCheckpoint, &Path) -> Result<(), String>,
    ) -> Result<(), BrokerOpError> {
        self.apply_fresh_worktree_root_recovery_with_checkpoint_and_sync(
            confirmed_digest,
            checkpoint,
            sync_bound_directory,
        )
    }

    pub(super) fn apply_fresh_worktree_root_recovery_with_checkpoint_and_sync(
        &mut self,
        confirmed_digest: &str,
        checkpoint: impl FnMut(FreshRootRecoveryApplyCheckpoint, &Path) -> Result<(), String>,
        sync_directory: impl FnMut(&Path, &BoundDirectoryIdentity) -> Result<(), String>,
    ) -> Result<(), BrokerOpError> {
        self.apply_fresh_worktree_root_recovery_with_checkpoint_and_sync_and_marker_file(
            confirmed_digest,
            checkpoint,
            sync_directory,
            |root, marker, expected_root, expected_file| {
                sync_fresh_root_recovery_marker_file(root, marker, expected_root, expected_file)
            },
        )
    }
}
