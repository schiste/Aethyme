//! Removing completion and template markers.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn invalidate_completion_marker(
    fd: libc::c_int,
    path: &Path,
    expected: Option<CompletionMarker>,
    budget: &mut Budget,
) -> Result<(), CacheGcFsError> {
    let marker_path = path.join(".complete");
    let marker = CString::new(".complete").expect("constant has no NUL");
    let before = match fs::stat_at(fd, &marker, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error("marker_unreadable", &marker_path, error)),
    };
    let Some(expected) = expected else {
        return Err(CacheGcFsError::new(
            "used_since_plan",
            "build became complete after deletion was planned",
        ));
    };
    if fs::file_type(&before) != libc::S_IFREG || identity(&before) != expected.identity {
        return Err(CacheGcFsError::new(
            "used_since_plan",
            "completion marker changed after deletion was planned",
        ));
    }
    budget.visit()?;
    let file = fs::openat_regular(fd, &marker, &marker_path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let opened = fs::fstat(file.as_raw_fd(), &marker_path)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    verify_same(&before, &opened, &marker_path)?;
    verify_same_mount(fd, path, file.as_raw_fd(), &marker_path)?;
    let modified = file
        .metadata()
        .and_then(|metadata| metadata.modified())
        .map_err(|error| io_error("marker_unreadable", &marker_path, error))?;
    if modified != expected.modified {
        return Err(CacheGcFsError::new(
            "used_since_plan",
            "completion marker was updated after deletion was planned",
        ));
    }
    let named = fs::stat_at(fd, &marker, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    verify_same(&before, &named, &marker_path)?;
    budget.check()?;
    // SAFETY: the marker name is one component relative to the pinned build
    // descriptor; unlinkat removes the marker itself without following it.
    if unsafe { libc::unlinkat(fd, marker.as_ptr(), 0) } < 0 {
        return Err(io_error(
            "delete_failed",
            &marker_path,
            std::io::Error::last_os_error(),
        ));
    }
    // SAFETY: `fd` is the pinned build directory whose marker entry was just
    // removed; syncing it makes marker invalidation durable before payload
    // deletion starts.
    if unsafe { libc::fsync(fd) } < 0 {
        return Err(io_error(
            "marker_sync_failed",
            &marker_path,
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(clippy::too_many_arguments)] // Keep each deletion-proof identity and hook explicit.
pub(crate) fn remove_template_marker(
    environment_root: &Path,
    expected_cache_path: &Path,
    expected_cache_identity: CacheFsIdentity,
    repository: &str,
    component: &str,
    marker_name: &str,
    expected_parent_identity: CacheFsIdentity,
    expected_marker_identity: CacheFsIdentity,
    expected_contents: &[u8],
    before_unlink: impl FnOnce(libc::c_int, &[u8]) -> Result<(), String>,
    deadline: Option<Instant>,
) -> Result<DeleteOutcome, CacheGcFsError> {
    let budget = Budget::new(deadline);
    budget.check()?;
    let cache = open_cache_root(environment_root)?.ok_or_else(|| {
        CacheGcFsError::new("identity_changed", "environment state root disappeared")
    })?;
    if cache.path != expected_cache_path || cache.identity != expected_cache_identity {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "environment cache root changed since template inventory",
        ));
    }
    let Some((parent_fd, parent_stat, parent_path)) =
        open_template_parent(&cache, repository, component)?
    else {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "template marker parent disappeared since inventory",
        ));
    };
    if identity(&parent_stat) != expected_parent_identity {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "template marker parent changed since inventory",
        ));
    }
    if marker_name.is_empty()
        || marker_name == "."
        || marker_name == ".."
        || marker_name.contains('/')
        || marker_name.contains('\0')
    {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            "template marker name is not one component",
        ));
    }
    let name = CString::new(marker_name)
        .map_err(|_| CacheGcFsError::new("unsafe_path", "template marker name contains NUL"))?;
    let marker_path = parent_path.join(marker_name);
    let before = fs::stat_at(parent_fd.as_raw_fd(), &name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    if fs::file_type(&before) != libc::S_IFREG
        || identity(&before) != expected_marker_identity
        || !has_bounded_file_size(before.st_size, MAX_TEMPLATE_MARKER_BYTES)
    {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "template marker identity or type changed since inventory",
        ));
    }
    let file = fs::openat_regular(parent_fd.as_raw_fd(), &name, &marker_path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let opened = fs::fstat(file.as_raw_fd(), &marker_path)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    verify_same(&before, &opened, &marker_path)?;
    verify_same_mount(
        parent_fd.as_raw_fd(),
        &parent_path,
        file.as_raw_fd(),
        &marker_path,
    )?;
    let mut bytes = Vec::with_capacity(before.st_size as usize);
    file.take((MAX_TEMPLATE_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| io_error("metadata_unreadable", &marker_path, error))?;
    if bytes.len() > MAX_TEMPLATE_MARKER_BYTES || bytes != expected_contents {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "template marker contents changed since inventory",
        ));
    }
    let named = fs::stat_at(parent_fd.as_raw_fd(), &name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    verify_same(&before, &named, &marker_path)?;
    budget.check()?;
    before_unlink(parent_fd.as_raw_fd(), &bytes)
        .map_err(|error| CacheGcFsError::new("template_destroy_failed", error))?;
    // The hook has its own configured timeout. Start a fresh bounded
    // filesystem budget for the identity recheck and marker unlink.
    let budget = Budget::new(None);
    budget.check()?;

    // The hook has succeeded. If it removed the marker itself, sync its pinned
    // parent and report completion; otherwise remove only the original file.
    let after_hook = match fs::stat_at(parent_fd.as_raw_fd(), &name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // SAFETY: `parent_fd` is the pinned component directory whose
            // marker entry the successful hook removed.
            if unsafe { libc::fsync(parent_fd.as_raw_fd()) } < 0 {
                return Err(io_error(
                    "marker_sync_failed",
                    &marker_path,
                    io::Error::last_os_error(),
                ));
            }
            return Ok(DeleteOutcome::Removed);
        }
        Err(error) => return Err(io_error("entry_unreadable", &marker_path, error)),
    };
    if fs::file_type(&after_hook) != libc::S_IFREG
        || identity(&after_hook) != expected_marker_identity
        || !has_bounded_file_size(after_hook.st_size, MAX_TEMPLATE_MARKER_BYTES)
    {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "template marker was replaced while template_destroy ran; replacement retained",
        ));
    }
    let after_file = fs::openat_regular(parent_fd.as_raw_fd(), &name, &marker_path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let opened_after = fs::fstat(after_file.as_raw_fd(), &marker_path)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    verify_same(&after_hook, &opened_after, &marker_path)?;
    verify_same_mount(
        parent_fd.as_raw_fd(),
        &parent_path,
        after_file.as_raw_fd(),
        &marker_path,
    )?;
    let mut after_bytes = Vec::with_capacity(after_hook.st_size.max(0) as usize);
    after_file
        .take((MAX_TEMPLATE_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut after_bytes)
        .map_err(|error| io_error("metadata_unreadable", &marker_path, error))?;
    if after_bytes != bytes {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "template marker contents changed while template_destroy ran; replacement retained",
        ));
    }
    let named_after = fs::stat_at(parent_fd.as_raw_fd(), &name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("entry_unreadable", &marker_path, error))?;
    verify_same(&after_hook, &named_after, &marker_path)?;
    // SAFETY: `name` is one component relative to the pinned component
    // directory; unlinkat removes the marker itself without following links.
    if unsafe { libc::unlinkat(parent_fd.as_raw_fd(), name.as_ptr(), 0) } < 0 {
        return Err(io_error(
            "delete_failed",
            &marker_path,
            io::Error::last_os_error(),
        ));
    }
    // SAFETY: `parent_fd` is the pinned component directory whose marker was
    // just removed; syncing makes that removal durable.
    if unsafe { libc::fsync(parent_fd.as_raw_fd()) } < 0 {
        return Err(io_error(
            "marker_sync_failed",
            &marker_path,
            io::Error::last_os_error(),
        ));
    }
    Ok(DeleteOutcome::Removed)
}
