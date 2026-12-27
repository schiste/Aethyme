//! Refusals and I/O failures.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn scan_refusal(message: &str) -> HostResourceError {
    managed_storage_refusal("managed_storage_inventory_incomplete", message)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn io_failure(path: &Path) -> HostResourceError {
    HostResourceError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::last_os_error(),
    }
}
