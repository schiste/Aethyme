//! Bytes of a cache directory.

#[cfg(test)]
use super::*;

#[cfg(test)]
pub(super) fn directory_bytes(path: &Path) -> Result<Option<u64>, PreparationError> {
    directory_bytes_with_limits(path, SharedCacheScanLimits::default())
}

#[cfg(target_os = "linux")]
pub(super) fn shared_cache_stat_device(device: libc::dev_t) -> Option<u64> {
    Some(device)
}

#[cfg(target_os = "macos")]
pub(super) fn shared_cache_stat_device(device: libc::dev_t) -> Option<u64> {
    u64::try_from(device).ok()
}
