//! The client side of the daemon socket.

use super::*;

impl RuntimeBundlePin {
    /// Pin an immutable bundle by its single safe directory name. Callers
    /// must hold the shared installation update lock until this succeeds.
    pub fn acquire_shared(managed_root: &Path, bundle_name: &str) -> std::io::Result<Self> {
        validate_bundle_name(bundle_name)?;
        let path = open_runtime_pin_file(managed_root, bundle_name, true)?;
        path.file.lock_shared()?;
        Ok(path)
    }

    /// Try the updater's exclusive claim. A busy pin means an active consumer;
    /// a missing pin means no consumer has registered this bundle.
    pub fn try_acquire_exclusive(
        managed_root: &Path,
        bundle_name: &str,
    ) -> std::io::Result<RuntimeBundlePinAttempt> {
        try_exclusive_runtime_pin(managed_root, bundle_name, validate_bundle_name)
    }

    /// Check a stale installer directory without accepting its name as a live
    /// runtime identity. The caller must hold the exclusive installation lock.
    /// `None` preserves an unsupported name; malformed pin files remain errors.
    pub fn try_acquire_exclusive_for_cleanup(
        managed_root: &Path,
        bundle_name: &str,
    ) -> std::io::Result<Option<RuntimeBundlePinAttempt>> {
        if validate_cleanup_component(bundle_name).is_err() {
            return Ok(None);
        }
        try_exclusive_runtime_pin(managed_root, bundle_name, validate_cleanup_component).map(Some)
    }
}
