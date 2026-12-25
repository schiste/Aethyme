//! The lock on the cache root.

use super::*;

pub(super) fn file_identity(file: &File) -> io::Result<FileIdentity> {
    let metadata = file.metadata()?;
    if !is_private_owned_file(&metadata) || metadata.len() != 0 {
        return Err(invalid_record(
            "preparation-cache root lock must be a private empty regular file",
        ));
    }
    Ok(FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

pub(super) fn open_or_create_preparation_root_lock(
    directory: &File,
    name: &CStr,
) -> io::Result<File> {
    // SAFETY: `directory` owns an open directory descriptor and `name` is a
    // NUL-terminated component. O_NOFOLLOW prevents opening a symlink, and
    // O_EXCL makes the create attempt fail rather than replace an existing file.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR
                | libc::O_CREAT
                | libc::O_EXCL
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
            0o600 as libc::mode_t as libc::c_uint,
        )
    };
    let (fd, created) = if fd >= 0 {
        (fd, true)
    } else {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        // SAFETY: `directory` owns an open directory descriptor and `name` is a
        // NUL-terminated component. O_NOFOLLOW rejects a symlink replacement.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDWR | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        (fd, false)
    };
    // SAFETY: fd is the fresh descriptor returned by successful openat above.
    let lock = unsafe { File::from_raw_fd(fd) };
    if created {
        normalize_created_file_mode(&lock, 0o600 as libc::mode_t)?;
    }
    let identity = file_identity(&lock)?;
    ensure_component_identity(directory.as_raw_fd(), name, identity)?;
    if created {
        lock.sync_all()?;
        directory.sync_all()?;
    }
    Ok(lock)
}

pub(super) fn acquire_preparation_root_lock(lock: &File, deadline: Instant) -> io::Result<()> {
    loop {
        // SAFETY: flock operates on a live descriptor and does not dereference
        // memory owned by this crate.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        let lock_busy = error
            .raw_os_error()
            .is_some_and(|code| code == libc::EWOULDBLOCK || code == libc::EAGAIN);
        if !lock_busy || Instant::now() >= deadline {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn ensure_cache_root_path_identity(
    path: &Path,
    pinned_directory: &File,
    expected_identity: &DirectoryIdentity,
    deadline: Instant,
) -> io::Result<()> {
    if std::fs::canonicalize(path)? != path {
        return Err(invalid_record(
            "preparation-cache root path is no longer canonical",
        ));
    }
    let path_directory = open_real_directory_chain(path, deadline)?;
    let pinned_identity = identity_for_directory(pinned_directory)?;
    let current_identity = identity_for_directory(&path_directory)?;
    if !pinned_identity.same_directory(expected_identity)
        || !current_identity.same_directory(expected_identity)
    {
        return Err(invalid_record(
            "preparation-cache root path was replaced during initialization",
        ));
    }
    Ok(())
}
