//! Comparing file and filesystem identity.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn same_identity(left: &libc::stat, right: &libc::stat) -> bool {
    left.st_dev == right.st_dev
        && left.st_ino == right.st_ino
        && file_type(left) == file_type(right)
        && left.st_mode == right.st_mode
        && left.st_size == right.st_size
        && left.st_blocks == right.st_blocks
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn ensure_same_identity(
    expected: &libc::stat,
    actual: &libc::stat,
    message: &str,
) -> Result<(), HostResourceError> {
    if same_identity(expected, actual) {
        Ok(())
    } else {
        Err(scan_refusal(message))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn parse_filesystem_identity(value: &str) -> Result<u64, HostResourceError> {
    let Some(hex) = value.strip_prefix("unix-dev:") else {
        return Err(managed_storage_refusal(
            "managed_storage_filesystem_invalid",
            "filesystem identity is not an operating-system device identity",
        ));
    };
    u64::from_str_radix(hex, 16).map_err(|_| {
        managed_storage_refusal(
            "managed_storage_filesystem_invalid",
            "filesystem identity has an invalid device encoding",
        )
    })
}

// libc::dev_t is u64 on Linux and i32 on macOS. Normalize at one boundary.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(
    clippy::unnecessary_cast,
    reason = "libc::dev_t differs across supported operating systems"
)]
pub(crate) fn device_id(stat: &libc::stat) -> u64 {
    stat.st_dev as u64
}
