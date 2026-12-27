//! Bytes that are not shared.

use super::*;

/// The bytes of `path` no other file shares, as the filesystem reports them:
/// APFS's private size on macOS, the extents without the shared flag from
/// FIEMAP on Linux. `None` when the filesystem cannot say.
#[cfg(target_os = "macos")]
pub(crate) fn unshared_bytes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    /// `struct attrlist` from `<sys/attr.h>`.
    // The kernel reads and writes these fields; Rust reads only some.
    #[allow(dead_code)]
    #[repr(C)]
    struct AttributeList {
        bitmap_count: u16,
        reserved: u16,
        common: u32,
        volume: u32,
        directory: u32,
        file: u32,
        fork: u32,
    }
    const ATTR_BIT_MAP_COUNT: u16 = 5;
    /// `ATTR_CMNEXT_PRIVATESIZE`: an `off_t`, the bytes of the file's
    /// blocks that no clone shares. Requested in the fork group with
    /// `FSOPT_ATTR_CMN_EXTENDED`.
    const ATTR_CMNEXT_PRIVATESIZE: u32 = 0x0000_0008;
    const FSOPT_NOFOLLOW: u32 = 0x0000_0001;
    const FSOPT_ATTR_CMN_EXTENDED: u32 = 0x0000_0020;

    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut request = AttributeList {
        bitmap_count: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        common: 0,
        volume: 0,
        directory: 0,
        file: 0,
        fork: ATTR_CMNEXT_PRIVATESIZE,
    };
    // A u32 length, then the 8-byte private size at offset 4 (attributes
    // are packed on 4-byte boundaries).
    let mut reply = [0_u8; 16];
    // SAFETY: `path` is NUL-terminated, `request` is a valid attribute list
    // and `reply` is writable for its full length; all outlive the call.
    let result = unsafe {
        libc::getattrlist(
            path.as_ptr(),
            (&mut request as *mut AttributeList).cast::<libc::c_void>(),
            reply.as_mut_ptr().cast::<libc::c_void>(),
            reply.len(),
            FSOPT_NOFOLLOW | FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if result != 0 {
        return None;
    }
    let length = u32::from_ne_bytes([reply[0], reply[1], reply[2], reply[3]]);
    if length < 12 {
        return None;
    }
    let mut size = [0_u8; 8];
    size.copy_from_slice(&reply[4..12]);
    u64::try_from(i64::from_ne_bytes(size)).ok()
}

#[cfg(target_os = "linux")]
pub(crate) fn unshared_bytes(path: &Path) -> Option<u64> {
    use std::os::fd::AsRawFd;
    /// `FS_IOC_FIEMAP`, `_IOWR('f', 11, struct fiemap)`, spelled out so glibc
    /// and musl (whose `ioctl` request types differ) build the same call.
    const FS_IOC_FIEMAP: u32 = 0xC020_660B;
    const FIEMAP_EXTENT_LAST: u32 = 0x0000_0001;
    const FIEMAP_EXTENT_SHARED: u32 = 0x0000_2000;
    const BATCH: usize = 32;
    /// `struct fiemap_extent` from `<linux/fiemap.h>`.
    // The kernel reads and writes these fields; Rust reads only some.
    #[allow(dead_code)]
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Extent {
        logical: u64,
        physical: u64,
        length: u64,
        reserved64: [u64; 2],
        flags: u32,
        reserved: [u32; 3],
    }
    /// `struct fiemap` followed by room for `BATCH` extents.
    // The kernel reads and writes these fields; Rust reads only some.
    #[allow(dead_code)]
    #[repr(C)]
    struct Request {
        start: u64,
        length: u64,
        flags: u32,
        mapped_extents: u32,
        extent_count: u32,
        reserved: u32,
        extents: [Extent; BATCH],
    }
    const EMPTY: Extent = Extent {
        logical: 0,
        physical: 0,
        length: 0,
        reserved64: [0; 2],
        flags: 0,
        reserved: [0; 3],
    };

    let file = fs::File::open(path).ok()?;
    let mut unshared = 0_u64;
    let mut start = 0_u64;
    loop {
        let mut request = Request {
            start,
            length: u64::MAX - start,
            flags: 0,
            mapped_extents: 0,
            extent_count: BATCH as u32,
            reserved: 0,
            extents: [EMPTY; BATCH],
        };
        // SAFETY: the descriptor is open for the call, and `request` is a
        // `struct fiemap` with room for `extent_count` extents.
        let result = unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                FS_IOC_FIEMAP as _,
                &mut request as *mut Request,
            )
        };
        if result != 0 {
            return None;
        }
        let mapped = (request.mapped_extents as usize).min(BATCH);
        if mapped == 0 {
            return Some(unshared);
        }
        for extent in &request.extents[..mapped] {
            if extent.flags & FIEMAP_EXTENT_SHARED == 0 {
                unshared = unshared.saturating_add(extent.length);
            }
            if extent.flags & FIEMAP_EXTENT_LAST != 0 {
                return Some(unshared);
            }
            start = extent.logical.saturating_add(extent.length);
        }
        if start == u64::MAX {
            return Some(unshared);
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn unshared_bytes(_path: &Path) -> Option<u64> {
    None
}
