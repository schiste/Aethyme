//! Appending to and tailing the prune log.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn append_prune_log(
    cache_fd: libc::c_int,
    environment_root: &Path,
    cache_path: &Path,
    cache_identity: CacheFsIdentity,
    cap: u64,
    text: &str,
) -> Result<(), CacheGcFsError> {
    // The root check also applies the normal cap rotation through the selected
    // cache path. Actual writes remain anchored to the cache fd retained when
    // the prune sink was created.
    let _validated = open_prune_log(environment_root, cache_path, cache_identity, cap)?;
    verify_cache_root_fd(cache_fd, cache_path, cache_identity)?;
    let name = CString::new("prune.log").expect("constant has no NUL");
    let path = cache_path.join("prune.log");
    let mut file = open_log_file(cache_fd, cache_path, &name, &path, true)?;
    let before = fs::fstat(file.as_raw_fd(), &path)
        .map_err(|error| io_error("log_unreadable", &path, error))?;
    verify_same_mount(cache_fd, cache_path, file.as_raw_fd(), &path)?;
    file.write_all(text.as_bytes())
        .map_err(|error| io_error("log_write_failed", &path, error))?;
    let opened_after = fs::fstat(file.as_raw_fd(), &path)
        .map_err(|error| io_error("log_write_failed", &path, error))?;
    verify_same_object(&before, &opened_after, &path)?;
    let named_after = fs::stat_at(cache_fd, &name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("log_write_failed", &path, error))?;
    verify_same(&opened_after, &named_after, &path)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn open_existing_log(
    cache_fd: libc::c_int,
    cache_path: &Path,
    name: &std::ffi::CStr,
) -> Result<Option<File>, CacheGcFsError> {
    let name_text = name.to_string_lossy();
    let path = cache_path.join(name_text.as_ref());
    let before = match fs::stat_at(cache_fd, name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("log_unreadable", &path, error)),
    };
    if fs::file_type(&before) != libc::S_IFREG || before.st_nlink != 1 {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} is not a singly-linked regular prune log",
                path.display()
            ),
        ));
    }
    let file = fs::openat_regular(cache_fd, name, &path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let opened = fs::fstat(file.as_raw_fd(), &path)
        .map_err(|error| io_error("log_unreadable", &path, error))?;
    verify_same(&before, &opened, &path)?;
    verify_same_mount(cache_fd, cache_path, file.as_raw_fd(), &path)?;
    let named = fs::stat_at(cache_fd, name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("log_unreadable", &path, error))?;
    verify_same(&opened, &named, &path)?;
    Ok(Some(file))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn tail_prune_log(
    cache_fd: libc::c_int,
    environment_root: &Path,
    cache_path: &Path,
    cache_identity: CacheFsIdentity,
    lines: usize,
) -> Result<Vec<String>, CacheGcFsError> {
    validate_cache_root_path(environment_root, cache_path, cache_identity)?;
    verify_cache_root_fd(cache_fd, cache_path, cache_identity)?;
    let current_name = CString::new("prune.log").expect("constant has no NUL");
    let rotated_name = CString::new("prune.log.1").expect("constant has no NUL");
    let mut current = open_existing_log(cache_fd, cache_path, &current_name)?;
    let mut rotated = open_existing_log(cache_fd, cache_path, &rotated_name)?;
    let mut collected = match current.as_mut() {
        Some(file) => read_log_tail(file, lines)
            .map_err(|error| io_error("log_read_failed", &cache_path.join("prune.log"), error))?,
        None => Vec::new(),
    };
    if collected.len() < lines
        && let Some(file) = rotated.as_mut()
    {
        let mut older = read_log_tail(file, lines - collected.len())
            .map_err(|error| io_error("log_read_failed", &cache_path.join("prune.log.1"), error))?;
        older.append(&mut collected);
        collected = older;
    }
    Ok(collected)
}
