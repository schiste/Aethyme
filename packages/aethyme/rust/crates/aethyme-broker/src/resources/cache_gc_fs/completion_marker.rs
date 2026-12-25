//! Reading the completion marker of a build.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn completion_marker(
    fd: libc::c_int,
    path: &Path,
) -> Result<Option<CompletionMarker>, CacheGcFsError> {
    let name = CString::new(".complete").expect("constant has no NUL");
    let before = match fs::stat_at(fd, &name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(io_error(
                "marker_unreadable",
                &path.join(".complete"),
                error,
            ));
        }
    };
    if fs::file_type(&before) != libc::S_IFREG {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!("{} is not a regular file", path.join(".complete").display()),
        ));
    }
    let marker = fs::openat_regular(fd, &name, &path.join(".complete"))
        .map_err(|error| CacheGcFsError::new("marker_unreadable", error.to_string()))?;
    let opened = fs::fstat(marker.as_raw_fd(), &path.join(".complete"))
        .map_err(|error| CacheGcFsError::new("marker_unreadable", error.to_string()))?;
    verify_same(&before, &opened, &path.join(".complete"))?;
    verify_same_mount(fd, path, marker.as_raw_fd(), &path.join(".complete"))?;
    let modified = marker
        .metadata()
        .and_then(|metadata| metadata.modified())
        .map_err(|error| io_error("marker_unreadable", &path.join(".complete"), error))?;
    let after = fs::stat_at(fd, &name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("marker_unreadable", &path.join(".complete"), error))?;
    verify_same(&before, &after, &path.join(".complete"))?;
    Ok(Some(CompletionMarker {
        identity: identity(&before),
        modified,
        last_used_at_ms: modified
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_millis() as i64),
    }))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn last_used_at_ms(fd: libc::c_int, path: &Path) -> Result<Option<i64>, CacheGcFsError> {
    Ok(completion_marker(fd, path)?.and_then(|marker| marker.last_used_at_ms))
}
