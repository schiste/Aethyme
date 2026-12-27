//! Free and total space of a volume.

use super::*;

/// Free and total bytes of the volume holding `path`.
pub fn statvfs(path: &Path) -> Option<(u64, u64)> {
    let free = crate::disk_headroom::available_bytes(path)?;
    let total = total_bytes(path).unwrap_or(0);
    Some((free, total))
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
fn total_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: `c_path` is a valid NUL-terminated string and `stat` is a
    // zeroed, writable statvfs the call fills in.
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        Some(u64::from(stat.f_blocks).saturating_mul(u64::from(stat.f_frsize)))
    }
}

#[cfg(not(unix))]
fn total_bytes(_path: &Path) -> Option<u64> {
    None
}
