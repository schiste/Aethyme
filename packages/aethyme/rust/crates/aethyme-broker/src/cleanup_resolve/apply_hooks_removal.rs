//! Apply with the hooks and bundle writer a caller supplies.

use super::*;

impl Broker {
    pub(super) fn cleanup_resolve_apply_with_post_archive_hook<F>(
        &mut self,
        session_id: i64,
        confirm: &str,
        after_archive_verified: F,
    ) -> Result<CleanupResolveOutcome, BrokerOpError>
    where
        F: FnOnce(),
    {
        self.cleanup_resolve_apply_with_hooks(
            session_id,
            confirm,
            after_archive_verified,
            sync_archive_directory,
            |main_root, archive_root| {
                crate::disk_headroom::available_headroom_at_or_above_for(main_root, archive_root)
            },
        )
    }

    pub(super) fn cleanup_resolve_apply_with_hooks<F, S, H>(
        &mut self,
        session_id: i64,
        confirm: &str,
        after_archive_verified: F,
        sync_directory: S,
        headroom_for: H,
    ) -> Result<CleanupResolveOutcome, BrokerOpError>
    where
        F: FnOnce(),
        S: Fn(&Path) -> std::io::Result<()>,
        H: FnOnce(&Path, &Path) -> Option<crate::disk_headroom::DiskHeadroom>,
    {
        self.cleanup_resolve_apply_with_bundle_writer(
            session_id,
            confirm,
            after_archive_verified,
            sync_directory,
            headroom_for,
            RecoveryBundleWriter {
                max_bytes: MAX_RECOVERY_BUNDLE_BYTES,
                write_to: write_recovery_bundle_to_file,
            },
        )
    }

    pub(super) fn cleanup_resolve_apply_with_bundle_writer<F, S, H, B>(
        &mut self,
        session_id: i64,
        confirm: &str,
        after_archive_verified: F,
        sync_directory: S,
        headroom_for: H,
        bundle: RecoveryBundleWriter<B>,
    ) -> Result<CleanupResolveOutcome, BrokerOpError>
    where
        F: FnOnce(),
        S: Fn(&Path) -> std::io::Result<()>,
        H: FnOnce(&Path, &Path) -> Option<crate::disk_headroom::DiskHeadroom>,
        B: Fn(
            &GitRepo,
            &[String],
            &[String],
            u64,
            Instant,
            &mut std::fs::File,
        ) -> Result<u64, String>,
    {
        self.cleanup_resolve_apply_with_bundle_writer_mode(
            session_id,
            confirm,
            after_archive_verified,
            sync_directory,
            headroom_for,
            false,
            false,
            None,
            None,
            None,
            bundle,
        )
    }
}
