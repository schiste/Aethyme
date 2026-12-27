//! Which directory object a path names.

use super::*;

pub(super) fn invalid(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn directory_identity(
    path: &Path,
    metadata: &Metadata,
) -> io::Result<Option<DirectoryIdentity>> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(invalid)?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: path is NUL terminated and stat points to writable storage of the
    // exact type statfs requires. Read it only after a successful call.
    if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful statfs initialized the structure (zeroed above too).
    let stat = unsafe { stat.assume_init() };
    // fsid_t exposes no portable field accessor. Retain its raw bytes for
    // legacy records and pin-time checks; macOS registry identity uses the
    // filesystem UUID below because f_fsid and st_dev can change on remount.
    // SAFETY: the slice covers only the initialized f_fsid field's bytes.
    let filesystem = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!(stat.f_fsid).cast::<u8>(),
            std::mem::size_of_val(&stat.f_fsid),
        )
    }
    .to_vec();
    #[cfg(target_os = "macos")]
    let volume_uuid = Some(macos_volume_uuid(path.as_ptr())?);
    #[cfg(target_os = "linux")]
    let volume_uuid = None;
    Ok(Some(DirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        filesystem,
        volume_uuid,
    }))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn directory_identity(
    _path: &Path,
    _metadata: &Metadata,
) -> io::Result<Option<DirectoryIdentity>> {
    Ok(None)
}

pub(super) fn real_directory(path: &Path) -> io::Result<Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid(format!(
            "{} is not a real directory",
            path.display()
        )));
    }
    Ok(metadata)
}
