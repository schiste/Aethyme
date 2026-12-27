//! Refusals of a cache scan.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn shared_cache_scan_deadline_exceeded(
    started: Instant,
    limits: SharedCacheScanLimits,
) -> bool {
    started.elapsed() >= limits.max_elapsed
}

pub(super) fn shared_cache_scan_refusal(path: &Path, reason: &str) -> PreparationError {
    PreparationError::StorageUnavailable {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn shared_cache_scan_io_refusal(
    path: &Path,
    source: &std::io::Error,
) -> PreparationError {
    PreparationError::StorageUnavailable {
        path: path.to_path_buf(),
        reason: format!("cache inventory could not be read ({:?})", source.kind()),
    }
}
