//! Which filesystems the state may live on.

use super::*;

/// Filesystems whose flush behaviour the supported profile assumes.
#[cfg(target_os = "macos")]
pub(super) const SUPPORTED_FILESYSTEMS: &[&str] = &["apfs", "hfs"];

#[cfg(not(target_os = "macos"))]
pub(super) const SUPPORTED_FILESYSTEMS: &[&str] = &["ext4", "xfs", "btrfs"];

/// The filesystem type holding `path`, and whether it is local.
#[cfg(target_os = "macos")]
pub(crate) fn filesystem_of(path: &Path) -> (String, bool) {
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return ("unknown".into(), false);
    };
    // SAFETY: statfs is a plain struct of integers and byte arrays, for which
    // all-zero is valid; the call only writes into it.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid NUL-terminated string and `stat` is writable.
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return ("unknown".into(), false);
    }
    // SAFETY: the kernel NUL-terminates f_fstypename within its 16 bytes.
    let name = unsafe { std::ffi::CStr::from_ptr(stat.f_fstypename.as_ptr()) };
    let local = stat.f_flags & libc::MNT_LOCAL as u32 != 0;
    (name.to_string_lossy().into_owned(), local)
}

#[cfg(target_os = "linux")]
pub(crate) fn filesystem_of(path: &Path) -> (String, bool) {
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return ("unknown".into(), false);
    };
    // SAFETY: statfs is a plain struct of integers, for which all-zero is
    // valid; the call only writes into it.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a valid NUL-terminated string and `stat` is writable.
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return ("unknown".into(), false);
    }
    #[allow(clippy::unnecessary_cast)]
    let magic = stat.f_type as i64;
    let (name, local) = match magic {
        0xEF53 => ("ext4", true),
        0x5846_5342 => ("xfs", true),
        0x9123_683E => ("btrfs", true),
        0x0102_1994 => ("tmpfs", true),
        0x6969 => ("nfs", false),
        0x517B | 0xFF53_4D42 | 0xFE53_4D42 => ("smb", false),
        0x6573_5546 => ("fuse", false),
        _ => return (format!("0x{magic:x}"), true),
    };
    (name.to_string(), local)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn filesystem_of(_path: &Path) -> (String, bool) {
    ("unknown".into(), false)
}
