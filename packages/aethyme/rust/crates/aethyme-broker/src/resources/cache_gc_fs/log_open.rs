//! Opening the prune log.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn open_log_file(
    cache_fd: libc::c_int,
    cache_path: &Path,
    name: &std::ffi::CStr,
    path: &Path,
    create: bool,
) -> Result<File, CacheGcFsError> {
    let before = match fs::stat_at(cache_fd, name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => Some(stat),
        Err(error) if error.kind() == io::ErrorKind::NotFound && create => None,
        Err(error) => return Err(io_error("log_unreadable", path, error)),
    };
    if let Some(before) = before.as_ref()
        && (fs::file_type(before) != libc::S_IFREG || before.st_nlink != 1 || before.st_size < 0)
    {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} is not a singly-linked regular prune log",
                path.display()
            ),
        ));
    }

    let mut flags =
        libc::O_RDWR | libc::O_APPEND | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    if create {
        flags |= libc::O_CREAT;
    }
    // SAFETY: `cache_fd` is the pinned cache directory and `name` is a single
    // NUL-terminated component. O_NOFOLLOW prevents opening a symlink target.
    let raw = unsafe {
        libc::openat(
            cache_fd,
            name.as_ptr(),
            flags,
            0o600 as libc::mode_t as libc::c_uint,
        )
    };
    if raw < 0 {
        return Err(io_error("log_unreadable", path, io::Error::last_os_error()));
    }
    // SAFETY: openat returned a new owned descriptor, transferred exactly
    // once into File.
    let file = unsafe { File::from_raw_fd(raw) };
    let opened = fs::fstat(file.as_raw_fd(), path)
        .map_err(|error| io_error("log_unreadable", path, error))?;
    if fs::file_type(&opened) != libc::S_IFREG || opened.st_nlink != 1 || opened.st_size < 0 {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} is not a singly-linked regular prune log",
                path.display()
            ),
        ));
    }
    if let Some(before) = before.as_ref() {
        verify_same(before, &opened, path)?;
    }
    verify_same_mount(cache_fd, cache_path, file.as_raw_fd(), path)?;
    let named = fs::stat_at(cache_fd, name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("log_unreadable", path, error))?;
    verify_same(&opened, &named, path)?;
    Ok(file)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn open_prune_log(
    environment_root: &Path,
    expected_cache_path: &Path,
    expected_cache_identity: CacheFsIdentity,
    cap: u64,
) -> Result<CachePruneLog, CacheGcFsError> {
    let cache = open_cache_root(environment_root)?.ok_or_else(|| {
        CacheGcFsError::new("identity_changed", "environment cache root disappeared")
    })?;
    if cache.path != expected_cache_path || cache.identity != expected_cache_identity {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "environment cache root changed before opening the prune log",
        ));
    }
    let log_name = CString::new("prune.log").expect("constant has no NUL");
    let rotated_name = CString::new("prune.log.1").expect("constant has no NUL");
    let log_path = cache.path.join("prune.log");
    let rotated_path = cache.path.join("prune.log.1");

    let current_before =
        match fs::stat_at(cache.fd.as_raw_fd(), &log_name, libc::AT_SYMLINK_NOFOLLOW) {
            Ok(stat) => Some(stat),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error("log_unreadable", &log_path, error)),
        };
    if let Some(current_before) = current_before {
        if fs::file_type(&current_before) != libc::S_IFREG
            || current_before.st_nlink != 1
            || current_before.st_size < 0
        {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                format!(
                    "{} is not a singly-linked regular prune log",
                    log_path.display()
                ),
            ));
        }
        if current_before.st_size as u64 > cap {
            let current_file = open_log_file(
                cache.fd.as_raw_fd(),
                &cache.path,
                &log_name,
                &log_path,
                false,
            )?;
            let opened_current = fs::fstat(current_file.as_raw_fd(), &log_path)
                .map_err(|error| io_error("log_unreadable", &log_path, error))?;
            verify_same(&current_before, &opened_current, &log_path)?;
            // SAFETY: fchmod changes the already-opened regular log, not a
            // path that could be redirected through a symlink.
            if unsafe { libc::fchmod(current_file.as_raw_fd(), 0o600) } < 0 {
                return Err(io_error(
                    "log_unreadable",
                    &log_path,
                    io::Error::last_os_error(),
                ));
            }
            let rotated_before = match fs::stat_at(
                cache.fd.as_raw_fd(),
                &rotated_name,
                libc::AT_SYMLINK_NOFOLLOW,
            ) {
                Ok(stat) => Some(stat),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(io_error("log_unreadable", &rotated_path, error)),
            };
            if let Some(rotated_before) = rotated_before {
                if fs::file_type(&rotated_before) != libc::S_IFREG || rotated_before.st_nlink != 1 {
                    return Err(CacheGcFsError::new(
                        "unsafe_path",
                        format!(
                            "{} is not a singly-linked regular prune log",
                            rotated_path.display()
                        ),
                    ));
                }
                let rotated_file =
                    fs::openat_regular(cache.fd.as_raw_fd(), &rotated_name, &rotated_path)
                        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
                let opened_rotated = fs::fstat(rotated_file.as_raw_fd(), &rotated_path)
                    .map_err(|error| io_error("log_unreadable", &rotated_path, error))?;
                verify_same(&rotated_before, &opened_rotated, &rotated_path)?;
                verify_same_mount(
                    cache.fd.as_raw_fd(),
                    &cache.path,
                    rotated_file.as_raw_fd(),
                    &rotated_path,
                )?;
                let rotated_named = fs::stat_at(
                    cache.fd.as_raw_fd(),
                    &rotated_name,
                    libc::AT_SYMLINK_NOFOLLOW,
                )
                .map_err(|error| io_error("log_unreadable", &rotated_path, error))?;
                verify_same(&rotated_before, &rotated_named, &rotated_path)?;
                // SAFETY: the name is one component in the pinned cache root;
                // unlinkat removes the old log entry without following links.
                if unsafe { libc::unlinkat(cache.fd.as_raw_fd(), rotated_name.as_ptr(), 0) } < 0 {
                    return Err(io_error(
                        "log_rotation_failed",
                        &rotated_path,
                        io::Error::last_os_error(),
                    ));
                }
            }
            let current_named =
                fs::stat_at(cache.fd.as_raw_fd(), &log_name, libc::AT_SYMLINK_NOFOLLOW)
                    .map_err(|error| io_error("log_unreadable", &log_path, error))?;
            verify_same(&current_before, &current_named, &log_path)?;
            // SAFETY: both names are single components relative to the pinned
            // cache root; renameat moves the log entry and never follows it.
            if unsafe {
                libc::renameat(
                    cache.fd.as_raw_fd(),
                    log_name.as_ptr(),
                    cache.fd.as_raw_fd(),
                    rotated_name.as_ptr(),
                )
            } < 0
            {
                return Err(io_error(
                    "log_rotation_failed",
                    &log_path,
                    io::Error::last_os_error(),
                ));
            }
            // SAFETY: the cache root descriptor is open and owns the renamed
            // directory entries whose rotation is being made durable.
            if unsafe { libc::fsync(cache.fd.as_raw_fd()) } < 0 {
                return Err(io_error(
                    "log_rotation_failed",
                    &rotated_path,
                    io::Error::last_os_error(),
                ));
            }
        }
    }

    let current = open_log_file(
        cache.fd.as_raw_fd(),
        &cache.path,
        &log_name,
        &log_path,
        true,
    )?;
    // SAFETY: fchmod changes the mode of the already-opened regular log file,
    // not a path that could be redirected through a symlink.
    if unsafe { libc::fchmod(current.as_raw_fd(), 0o600) } < 0 {
        return Err(io_error(
            "log_unreadable",
            &log_path,
            io::Error::last_os_error(),
        ));
    }

    let rotated = match fs::stat_at(
        cache.fd.as_raw_fd(),
        &rotated_name,
        libc::AT_SYMLINK_NOFOLLOW,
    ) {
        Ok(_) => {
            let file = open_log_file(
                cache.fd.as_raw_fd(),
                &cache.path,
                &rotated_name,
                &rotated_path,
                false,
            )?;
            // SAFETY: fchmod changes the already-opened regular log, not a
            // path that could be redirected through a symlink.
            if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } < 0 {
                return Err(io_error(
                    "log_unreadable",
                    &rotated_path,
                    io::Error::last_os_error(),
                ));
            }
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error("log_unreadable", &rotated_path, error)),
    };
    drop(current);
    drop(rotated);
    Ok(CachePruneLog {
        cache_fd: cache.fd,
        environment_root: environment_root.to_path_buf(),
        cache_identity: cache.identity,
        cache_path: cache.path,
        cap,
    })
}
