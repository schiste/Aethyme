//! Bounded reads of small files.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn read_key(fd: libc::c_int, path: &Path) -> Result<Option<String>, CacheGcFsError> {
    let name = CString::new(".key").expect("constant has no NUL");
    let before = match fs::stat_at(fd, &name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("metadata_unreadable", &path.join(".key"), error)),
    };
    if fs::file_type(&before) != libc::S_IFREG
        || before.st_size < 0
        || before.st_size as usize > MAX_KEY_BYTES
    {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} is not a bounded regular file",
                path.join(".key").display()
            ),
        ));
    }
    let file = fs::openat_regular(fd, &name, &path.join(".key"))
        .map_err(|error| CacheGcFsError::new("metadata_unreadable", error.to_string()))?;
    let opened = fs::fstat(file.as_raw_fd(), &path.join(".key"))
        .map_err(|error| CacheGcFsError::new("metadata_unreadable", error.to_string()))?;
    verify_same(&before, &opened, &path.join(".key"))?;
    verify_same_mount(fd, path, file.as_raw_fd(), &path.join(".key"))?;
    let mut bytes = Vec::with_capacity(before.st_size as usize);
    file.take((MAX_KEY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| io_error("metadata_unreadable", &path.join(".key"), error))?;
    if bytes.len() > MAX_KEY_BYTES {
        return Err(CacheGcFsError::new(
            "metadata_limit",
            format!(
                "{} exceeds the metadata size limit",
                path.join(".key").display()
            ),
        ));
    }
    let after = fs::stat_at(fd, &name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("metadata_unreadable", &path.join(".key"), error))?;
    verify_same(&before, &after, &path.join(".key"))?;
    let key = String::from_utf8(bytes).map_err(|_| {
        CacheGcFsError::new(
            "metadata_invalid",
            format!("{} is not UTF-8", path.join(".key").display()),
        )
    })?;
    if key.is_empty() {
        return Err(CacheGcFsError::new(
            "metadata_invalid",
            format!("{} is empty", path.join(".key").display()),
        ));
    }
    Ok(Some(key))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn read_regular_file(
    directory_path: &Path,
    name: &str,
    max_bytes: usize,
    deadline: Option<Instant>,
) -> Result<Option<Vec<u8>>, CacheGcFsError> {
    let budget = Budget::new(deadline);
    budget.check()?;
    let directory = fs::open_absolute_directory_nofollow(directory_path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let name_c = CString::new(name)
        .map_err(|_| CacheGcFsError::new("unsafe_path", "file name contains NUL"))?;
    if name.is_empty() || name == "." || name == ".." || name.contains('/') {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            "file name must be one normal path component",
        ));
    }
    let path = directory_path.join(name);
    let before = match fs::stat_at(directory.as_raw_fd(), &name_c, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("metadata_unreadable", &path, error)),
    };
    if fs::file_type(&before) != libc::S_IFREG
        || before.st_size < 0
        || before.st_size as usize > max_bytes
    {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!("{} is not a bounded regular file", path.display()),
        ));
    }
    let file = fs::openat_regular(directory.as_raw_fd(), &name_c, &path)
        .map_err(|error| CacheGcFsError::new("metadata_unreadable", error.to_string()))?;
    let opened = fs::fstat(file.as_raw_fd(), &path)
        .map_err(|error| CacheGcFsError::new("metadata_unreadable", error.to_string()))?;
    verify_same(&before, &opened, &path)?;
    verify_same_mount(
        directory.as_raw_fd(),
        directory_path,
        file.as_raw_fd(),
        &path,
    )?;
    let mut bytes = Vec::with_capacity(before.st_size as usize);
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| io_error("metadata_unreadable", &path, error))?;
    if bytes.len() > max_bytes {
        return Err(CacheGcFsError::new(
            "metadata_limit",
            format!("{} exceeds the metadata size limit", path.display()),
        ));
    }
    budget.check()?;
    let after = fs::stat_at(directory.as_raw_fd(), &name_c, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("metadata_unreadable", &path, error))?;
    verify_same(&before, &after, &path)?;
    Ok(Some(bytes))
}
