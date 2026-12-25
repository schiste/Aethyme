//! Removals on platforms without cache support.

use super::*;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[allow(clippy::too_many_arguments)] // Keep each deletion-proof identity and hook explicit.
pub(crate) fn remove_template_marker(
    _environment_root: &Path,
    _expected_cache_path: &Path,
    _expected_cache_identity: CacheFsIdentity,
    _repository: &str,
    _component: &str,
    _marker_name: &str,
    _expected_parent_identity: CacheFsIdentity,
    _expected_marker_identity: CacheFsIdentity,
    _expected_contents: &[u8],
    _before_unlink: impl FnOnce(libc::c_int, &[u8]) -> Result<(), String>,
    _deadline: Option<Instant>,
) -> Result<DeleteOutcome, CacheGcFsError> {
    Err(CacheGcFsError::new(
        "unsupported_platform",
        "safe environment-cache template removal is supported only on macOS and Linux",
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[allow(clippy::too_many_arguments)] // Keep each deletion-proof identity and hook explicit.
pub(crate) fn remove_build(
    _environment_root: &Path,
    _expected_cache_path: &Path,
    _expected_cache_identity: CacheFsIdentity,
    _repository: &str,
    _component: &str,
    _digest: &str,
    _expected_build_identity: CacheFsIdentity,
    _expected_key: Option<&str>,
    _expected_last_used_at_ms: Option<i64>,
    _deletion_started: bool,
    _before_delete: impl FnOnce() -> Result<(), String>,
    _deadline: Option<Instant>,
) -> Result<DeleteOutcome, CacheGcFsError> {
    Err(CacheGcFsError::new(
        "unsupported_platform",
        "safe environment-cache removal is supported only on macOS and Linux",
    ))
}
