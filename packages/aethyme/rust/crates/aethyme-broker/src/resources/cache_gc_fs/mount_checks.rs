//! Whether a path stays on the same mount.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct MountIdentity(pub(super) Vec<u8>);

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn mount_identity(fd: libc::c_int, path: &Path) -> Result<MountIdentity, CacheGcFsError> {
    #[cfg(target_os = "linux")]
    {
        let empty = CString::new("").expect("constant has no NUL");
        let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
        // SAFETY: `fd` is an open descriptor and AT_EMPTY_PATH asks statx to
        // inspect that descriptor; `stat` points to writable storage.
        if unsafe {
            libc::statx(
                fd,
                empty.as_ptr(),
                libc::AT_EMPTY_PATH,
                libc::STATX_MNT_ID,
                stat.as_mut_ptr(),
            )
        } < 0
        {
            return Err(io_error(
                "mount_identity_unavailable",
                path,
                std::io::Error::last_os_error(),
            ));
        }
        // SAFETY: successful statx initialized the output structure.
        let stat = unsafe { stat.assume_init() };
        if stat.stx_mask & libc::STATX_MNT_ID == 0 {
            return Err(CacheGcFsError::new(
                "mount_identity_unavailable",
                format!("{} has no kernel mount identity", path.display()),
            ));
        }
        Ok(MountIdentity(stat.stx_mnt_id.to_ne_bytes().to_vec()))
    }

    #[cfg(target_os = "macos")]
    {
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
        // SAFETY: `fd` is an open descriptor and `stat` points to writable
        // storage for the fstatfs result.
        if unsafe { libc::fstatfs(fd, stat.as_mut_ptr()) } < 0 {
            return Err(io_error(
                "mount_identity_unavailable",
                path,
                std::io::Error::last_os_error(),
            ));
        }
        // SAFETY: successful fstatfs initialized the output structure.
        let stat = unsafe { stat.assume_init() };
        // SAFETY: fstatfs returns NUL-terminated mount and filesystem names.
        let mount_on = unsafe { CStr::from_ptr(stat.f_mntonname.as_ptr()) }.to_bytes();
        // SAFETY: fstatfs returns NUL-terminated mount and filesystem names.
        let mount_from = unsafe { CStr::from_ptr(stat.f_mntfromname.as_ptr()) }.to_bytes();
        // SAFETY: fstatfs returns a NUL-terminated filesystem type name.
        let filesystem_type = unsafe { CStr::from_ptr(stat.f_fstypename.as_ptr()) }.to_bytes();
        if mount_on.is_empty() || filesystem_type.is_empty() {
            return Err(CacheGcFsError::new(
                "mount_identity_unavailable",
                format!(
                    "{} has incomplete filesystem mount metadata",
                    path.display()
                ),
            ));
        }
        // SAFETY: the fsid is an initialized fixed-size C value. Reading its
        // object representation as bytes is valid for identity comparison.
        let fsid = unsafe {
            std::slice::from_raw_parts(
                (&stat.f_fsid as *const libc::fsid_t).cast::<u8>(),
                std::mem::size_of_val(&stat.f_fsid),
            )
        };
        let mut identity = Vec::new();
        for part in [fsid, mount_on, mount_from, filesystem_type] {
            identity.extend_from_slice(&(part.len() as u64).to_ne_bytes());
            identity.extend_from_slice(part);
        }
        Ok(MountIdentity(identity))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn verify_same_mount(
    parent_fd: libc::c_int,
    parent_path: &Path,
    child_fd: libc::c_int,
    child_path: &Path,
) -> Result<(), CacheGcFsError> {
    if mount_identity(parent_fd, parent_path)? != mount_identity(child_fd, child_path)? {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} crosses onto another mounted filesystem",
                child_path.display()
            ),
        ));
    }
    Ok(())
}
