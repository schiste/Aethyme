//! Reading the stable volume UUID on macOS.

use super::*;

#[cfg(any(target_os = "macos", test))]
pub(super) fn decode_volume_uuid_response(buffer: &[u8]) -> io::Result<[u8; 16]> {
    if buffer.len() < 4 {
        return Err(invalid("volume UUID response is truncated"));
    }
    let length = u32::from_ne_bytes(
        buffer[..4]
            .try_into()
            .map_err(|_| invalid("volume UUID response is truncated"))?,
    );
    if length != buffer.len() as u32 || length != 20 {
        return Err(invalid("volume UUID response has an unexpected size"));
    }
    let uuid: [u8; 16] = buffer[4..]
        .try_into()
        .map_err(|_| invalid("volume UUID response is truncated"))?;
    if uuid.iter().all(|byte| *byte == 0) {
        return Err(invalid("filesystem returned a nil volume UUID"));
    }
    Ok(uuid)
}

#[cfg(target_os = "macos")]
pub(super) fn macos_volume_uuid(path: *const libc::c_char) -> io::Result<[u8; 16]> {
    // Values are from Apple's sys/attr.h: ATTR_BIT_MAP_COUNT, ATTR_VOL_INFO,
    // ATTR_VOL_UUID, and FSOPT_NOFOLLOW. The SDK defines ATTR_VOL_UUID as a
    // uuid_t containing the filesystem UUID; getattrlist requires ATTR_VOL_INFO.
    const ATTR_BIT_MAP_COUNT: u16 = 5;
    const ATTR_VOL_INFO: u32 = 0x8000_0000;
    const ATTR_VOL_UUID: u32 = 0x0004_0000;
    const FSOPT_NOFOLLOW: libc::c_ulong = 0x0000_0001;

    let mut attrs = MacAttributeList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: 0,
        volattr: ATTR_VOL_INFO | ATTR_VOL_UUID,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    let mut buffer = [0_u8; 20];
    // SAFETY: path is a live NUL-terminated path, attrs follows the SDK's
    // attrlist layout, and buffer has room for the length plus one uuid_t.
    if unsafe {
        getattrlist(
            path,
            &mut attrs,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            FSOPT_NOFOLLOW,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    decode_volume_uuid_response(&buffer)
}

/// Capture a stable volume identity only while the exact no-follow object
/// observed by the caller remains in place. Never mint continuity for a
/// previously recorded witness: this helper is used at spawn/observation.
#[cfg(target_os = "macos")]
pub(crate) fn stable_volume_uuid_for_object(
    path: &Path,
    device: u64,
    inode: u64,
) -> io::Result<[u8; 16]> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let unchanged = || -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.file_type().is_symlink() || (metadata.dev(), metadata.ino()) != (device, inode)
        {
            return Err(invalid("volume identity object changed during capture"));
        }
        Ok(())
    };
    unchanged()?;
    let encoded = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(invalid)?;
    let uuid = macos_volume_uuid(encoded.as_ptr())?;
    unchanged()?;
    Ok(uuid)
}
