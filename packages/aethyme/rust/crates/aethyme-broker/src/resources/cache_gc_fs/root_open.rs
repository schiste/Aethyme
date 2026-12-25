//! Opening and verifying the cache root.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn open_cache_root(
    environment_root: &Path,
) -> Result<Option<CacheRoot>, CacheGcFsError> {
    match std::fs::symlink_metadata(environment_root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("root_unreadable", environment_root, error)),
        Ok(_) => {}
    }

    // Resolve the user-selected host-state spelling once, so configured
    // aliases (including macOS /var -> /private/var) are accepted. From this
    // boundary onward, every component is opened with O_NOFOLLOW.
    let canonical_environment_root = std::fs::canonicalize(environment_root)
        .map_err(|error| io_error("root_unreadable", environment_root, error))?;
    let root_fd = fs::open_absolute_directory_nofollow(&canonical_environment_root)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let root_stat = fs::fstat(root_fd.as_raw_fd(), &canonical_environment_root)
        .map_err(|error| CacheGcFsError::new("root_unreadable", error.to_string()))?;
    if fs::file_type(&root_stat) != libc::S_IFDIR {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            "selected environment state root is not a directory",
        ));
    }
    let cache_name = CString::new("cache").expect("constant has no NUL");
    let cache_path = canonical_environment_root.join("cache");
    let cache_stat = match fs::stat_at(root_fd.as_raw_fd(), &cache_name, libc::AT_SYMLINK_NOFOLLOW)
    {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("root_unreadable", &cache_path, error)),
    };
    if fs::file_type(&cache_stat) != libc::S_IFDIR {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!("{} is not a non-symlink directory", cache_path.display()),
        ));
    }
    let cache_fd = fs::openat_directory(root_fd.as_raw_fd(), &cache_name, &cache_path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let opened_cache_stat = fs::fstat(cache_fd.as_raw_fd(), &cache_path)
        .map_err(|error| CacheGcFsError::new("root_unreadable", error.to_string()))?;
    verify_same(&cache_stat, &opened_cache_stat, &cache_path)?;
    let device = fs::device_id(&cache_stat);
    Ok(Some(CacheRoot {
        path: cache_path,
        fd: cache_fd,
        identity: identity(&cache_stat),
        device,
    }))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn validate_cache_root_path(
    environment_root: &Path,
    expected_cache_path: &Path,
    expected_cache_identity: CacheFsIdentity,
) -> Result<(), CacheGcFsError> {
    let cache = open_cache_root(environment_root)?.ok_or_else(|| {
        CacheGcFsError::new("identity_changed", "environment cache root disappeared")
    })?;
    if cache.path != expected_cache_path || cache.identity != expected_cache_identity {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "environment cache root changed while the prune log was open",
        ));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn verify_cache_root_fd(
    cache_fd: libc::c_int,
    cache_path: &Path,
    expected_cache_identity: CacheFsIdentity,
) -> Result<(), CacheGcFsError> {
    let stat = fs::fstat(cache_fd, cache_path)
        .map_err(|error| io_error("root_unreadable", cache_path, error))?;
    if fs::file_type(&stat) != libc::S_IFDIR || identity(&stat) != expected_cache_identity {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "pinned environment cache root changed while pruning",
        ));
    }
    Ok(())
}
