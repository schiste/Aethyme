//! Sync marker state and remove temporaries.

use super::*;

pub(in super::super) fn sync_directory(
    directory: &File,
    path: &Path,
    identity: DirectoryIdentity,
) -> Result<(), BrokerError> {
    directory.sync_all().map_err(|source| BrokerError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    verify_directory_name(path, identity)
}

pub(in super::super) fn sync_marker_file(
    path: &Path,
    directory: &File,
    directory_identity: DirectoryIdentity,
    marker: &MarkerFile,
) -> Result<(), BrokerError> {
    if stat_at(directory, &marker.name)? != Some(marker.identity) {
        return Err(refusal("repository UUID marker changed before data sync"));
    }
    let name_c = c_name(&marker.name)?;
    // SAFETY: name_c is a single entry under the verified directory. The
    // descriptor is opened without following links and checked below.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name_c.as_ptr(),
            libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(BrokerError::Io {
            path: path.join(&marker.name),
            source: io::Error::last_os_error(),
        });
    }
    // SAFETY: fd is a newly opened descriptor owned by this function.
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata().map_err(|source| BrokerError::Io {
        path: path.join(&marker.name),
        source,
    })?;
    let identity = FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
        uid: metadata.uid(),
        mode: metadata.mode() & 0o777,
        links: metadata.nlink(),
        size: metadata.size(),
    };
    if !metadata.is_file() || identity != marker.identity {
        return Err(refusal(
            "repository UUID marker changed while opening for data sync",
        ));
    }
    file.sync_all().map_err(|source| BrokerError::Io {
        path: path.join(&marker.name),
        source,
    })?;
    let after = file.metadata().map_err(|source| BrokerError::Io {
        path: path.join(&marker.name),
        source,
    })?;
    let after_identity = FileIdentity {
        device: after.dev(),
        inode: after.ino(),
        uid: after.uid(),
        mode: after.mode() & 0o777,
        links: after.nlink(),
        size: after.size(),
    };
    if after_identity != marker.identity
        || stat_at(directory, &marker.name)? != Some(marker.identity)
    {
        return Err(refusal("repository UUID marker changed during data sync"));
    }
    verify_directory_name(path, directory_identity)
}

pub(in super::super) fn unlink_temporary(
    directory: &File,
    path: &Path,
    identity: DirectoryIdentity,
    temporary: &MarkerFile,
) -> Result<(), BrokerError> {
    if stat_at(directory, &temporary.name)? != Some(temporary.identity) {
        return Err(refusal("repository UUID temporary changed before cleanup"));
    }
    let name_c = c_name(&temporary.name)?;
    // SAFETY: name_c refers to one validated directory entry and the
    // directory fd anchors the unlink to the verified common directory.
    if unsafe { libc::unlinkat(directory.as_raw_fd(), name_c.as_ptr(), 0) } != 0 {
        return Err(BrokerError::Io {
            path: path.join(&temporary.name),
            source: io::Error::last_os_error(),
        });
    }
    sync_directory(directory, path, identity)
}
