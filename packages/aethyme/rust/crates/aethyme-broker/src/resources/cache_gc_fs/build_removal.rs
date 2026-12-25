//! Removing one cached build.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn remove_directory_contents(
    directory_fd: libc::c_int,
    path: &Path,
    initial_stat: &libc::stat,
    device: u64,
    budget: &mut Budget,
    preserve_gc_metadata: bool,
    depth: usize,
) -> Result<(), CacheGcFsError> {
    let initial = fs::fstat(directory_fd, path)
        .map_err(|error| CacheGcFsError::new("entry_unreadable", error.to_string()))?;
    verify_same_object(initial_stat, &initial, path)?;
    let names = read_names(directory_fd, path, budget)?;
    for name in names {
        if preserve_gc_metadata && name == ".key" {
            continue;
        }
        budget.visit()?;
        let child_path = path.join(&name);
        let c_name = c_name(&name, &child_path)?;
        let before = fs::stat_at(directory_fd, &c_name, libc::AT_SYMLINK_NOFOLLOW)
            .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
        if fs::device_id(&before) != device {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                format!("{} crosses onto another filesystem", child_path.display()),
            ));
        }
        if fs::file_type(&before) == libc::S_IFDIR {
            if depth >= MAX_DEPTH {
                return Err(CacheGcFsError::new(
                    "depth_limit",
                    format!(
                        "{} exceeds the cache removal depth limit",
                        child_path.display()
                    ),
                ));
            }
            let child = fs::openat_directory(directory_fd, &c_name, &child_path)
                .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
            let opened = fs::fstat(child.as_raw_fd(), &child_path)
                .map_err(|error| CacheGcFsError::new("entry_unreadable", error.to_string()))?;
            verify_same(&before, &opened, &child_path)?;
            verify_same_mount(directory_fd, path, child.as_raw_fd(), &child_path)?;
            remove_directory_contents(
                child.as_raw_fd(),
                &child_path,
                &before,
                device,
                budget,
                false,
                depth + 1,
            )?;
            let named_after = fs::stat_at(directory_fd, &c_name, libc::AT_SYMLINK_NOFOLLOW)
                .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
            verify_same_object(&before, &named_after, &child_path)?;
            // SAFETY: parent is an open directory, `c_name` is a single
            // NUL-terminated component, and AT_REMOVEDIR never follows links.
            if unsafe { libc::unlinkat(directory_fd, c_name.as_ptr(), libc::AT_REMOVEDIR) } < 0 {
                return Err(io_error(
                    "delete_failed",
                    &child_path,
                    std::io::Error::last_os_error(),
                ));
            }
        } else {
            if fs::file_type(&before) == libc::S_IFREG {
                let file = fs::openat_regular(directory_fd, &c_name, &child_path)
                    .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
                let opened = fs::fstat(file.as_raw_fd(), &child_path)
                    .map_err(|error| CacheGcFsError::new("entry_unreadable", error.to_string()))?;
                verify_same(&before, &opened, &child_path)?;
                verify_same_mount(directory_fd, path, file.as_raw_fd(), &child_path)?;
            }
            let named_after = fs::stat_at(directory_fd, &c_name, libc::AT_SYMLINK_NOFOLLOW)
                .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
            verify_same(&before, &named_after, &child_path)?;
            // SAFETY: unlinkat operates on one name relative to an open
            // directory and removes a symlink itself instead of following it.
            if unsafe { libc::unlinkat(directory_fd, c_name.as_ptr(), 0) } < 0 {
                return Err(io_error(
                    "delete_failed",
                    &child_path,
                    std::io::Error::last_os_error(),
                ));
            }
        }
    }
    let after = fs::fstat(directory_fd, path)
        .map_err(|error| CacheGcFsError::new("entry_unreadable", error.to_string()))?;
    verify_same_object(initial_stat, &after, path)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(clippy::too_many_arguments)] // Keep each deletion-proof identity and hook explicit.
pub(crate) fn remove_build(
    environment_root: &Path,
    expected_cache_path: &Path,
    expected_cache_identity: CacheFsIdentity,
    repository: &str,
    component: &str,
    digest: &str,
    expected_build_identity: CacheFsIdentity,
    expected_key: Option<&str>,
    expected_last_used_at_ms: Option<i64>,
    deletion_started: bool,
    before_delete: impl FnOnce() -> Result<(), String>,
    deadline: Option<Instant>,
) -> Result<DeleteOutcome, CacheGcFsError> {
    remove_build_with_marker_hook(
        environment_root,
        expected_cache_path,
        expected_cache_identity,
        repository,
        component,
        digest,
        expected_build_identity,
        expected_key,
        expected_last_used_at_ms,
        deletion_started,
        before_delete,
        || Ok(()),
        deadline,
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[allow(clippy::too_many_arguments)] // Keep each deletion-proof identity and hook explicit.
pub(super) fn remove_build_with_marker_hook(
    environment_root: &Path,
    expected_cache_path: &Path,
    expected_cache_identity: CacheFsIdentity,
    repository: &str,
    component: &str,
    digest: &str,
    expected_build_identity: CacheFsIdentity,
    expected_key: Option<&str>,
    expected_last_used_at_ms: Option<i64>,
    deletion_started: bool,
    before_delete: impl FnOnce() -> Result<(), String>,
    after_marker_invalidated: impl FnOnce() -> Result<(), String>,
    deadline: Option<Instant>,
) -> Result<DeleteOutcome, CacheGcFsError> {
    let mut budget = Budget::new(deadline);
    budget.check()?;
    let cache = open_cache_root(environment_root)?.ok_or_else(|| {
        CacheGcFsError::new("identity_changed", "environment state root disappeared")
    })?;
    if cache.path != expected_cache_path || cache.identity != expected_cache_identity {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "environment cache root changed since the plan",
        ));
    }
    let relative = [repository, component, digest];
    for name in relative {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\0')
        {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                "cache candidate contains an invalid path component",
            ));
        }
    }
    let Some((build_fd, build_stat, parent_fd, leaf_name, build_path)) =
        open_relative_directory(&cache, relative)?
    else {
        return Ok(DeleteOutcome::Gone);
    };
    if identity(&build_stat) != expected_build_identity
        || fs::file_type(&build_stat) != libc::S_IFDIR
    {
        return Err(CacheGcFsError::new(
            "identity_changed",
            "build directory identity changed since the plan",
        ));
    }
    let named_before = fs::stat_at(parent_fd.as_raw_fd(), &leaf_name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("entry_unreadable", &build_path, error))?;
    verify_same(&build_stat, &named_before, &build_path)?;

    let observed_key = read_key(build_fd.as_raw_fd(), &build_path)?;
    let key_is_expected = observed_key.as_deref() == expected_key;
    let key_removed_by_prior_attempt = deletion_started && observed_key.is_none();
    if !key_is_expected && !key_removed_by_prior_attempt {
        return Err(CacheGcFsError::new(
            "key_changed",
            "build cache key changed since the plan",
        ));
    }
    let observed_marker = completion_marker(build_fd.as_raw_fd(), &build_path)?;
    let observed_last_used = observed_marker.map(|marker| marker.last_used_at_ms);
    let last_used_is_expected = observed_last_used == Some(expected_last_used_at_ms);
    if (deletion_started && observed_marker.is_some())
        || (!deletion_started && !last_used_is_expected)
    {
        return Err(CacheGcFsError::new(
            "used_since_plan",
            "build was used or became complete after deletion was planned",
        ));
    }
    if !deletion_started {
        before_delete().map_err(|error| CacheGcFsError::new("journal_write_failed", error))?;
        invalidate_completion_marker(
            build_fd.as_raw_fd(),
            &build_path,
            observed_marker,
            &mut budget,
        )?;
        after_marker_invalidated()
            .map_err(|error| CacheGcFsError::new("deletion_interrupted", error))?;
    }
    remove_directory_contents(
        build_fd.as_raw_fd(),
        &build_path,
        &build_stat,
        cache.device,
        &mut budget,
        true,
        0,
    )?;

    // Keep the key until every other child is gone. The completion marker was
    // invalidated before payload deletion so readers cannot consume a partial
    // output; a resumed deletion refuses if a marker has reappeared.
    let key_name = CString::new(".key").expect("constant has no NUL");
    let key_path = build_path.join(".key");
    match fs::stat_at(build_fd.as_raw_fd(), &key_name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(key_stat) => {
            budget.visit()?;
            if fs::file_type(&key_stat) != libc::S_IFREG {
                return Err(CacheGcFsError::new(
                    "unsafe_path",
                    format!("{} is not a regular cache key", key_path.display()),
                ));
            }
            if read_key(build_fd.as_raw_fd(), &build_path)?.as_deref() != expected_key {
                return Err(CacheGcFsError::new(
                    "key_changed",
                    "build cache key changed during removal",
                ));
            }
            let named_key = fs::stat_at(build_fd.as_raw_fd(), &key_name, libc::AT_SYMLINK_NOFOLLOW)
                .map_err(|error| io_error("entry_unreadable", &key_path, error))?;
            verify_same(&key_stat, &named_key, &key_path)?;
            budget.check()?;
            // SAFETY: the cache-key name is one component relative to the
            // pinned build descriptor; unlinkat does not follow symlinks.
            if unsafe { libc::unlinkat(build_fd.as_raw_fd(), key_name.as_ptr(), 0) } < 0 {
                return Err(io_error(
                    "delete_failed",
                    &key_path,
                    std::io::Error::last_os_error(),
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && deletion_started => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && expected_key.is_none() => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(CacheGcFsError::new(
                "key_changed",
                "build cache key disappeared during removal",
            ));
        }
        Err(error) => return Err(io_error("entry_unreadable", &key_path, error)),
    }

    budget.visit()?;
    let named_after = fs::stat_at(parent_fd.as_raw_fd(), &leaf_name, libc::AT_SYMLINK_NOFOLLOW)
        .map_err(|error| io_error("entry_unreadable", &build_path, error))?;
    verify_same_object(&build_stat, &named_after, &build_path)?;
    // SAFETY: the build's parent is pinned, leaf_name is one component, and
    // AT_REMOVEDIR refuses links and non-empty replacement directories.
    if unsafe {
        libc::unlinkat(
            parent_fd.as_raw_fd(),
            leaf_name.as_ptr(),
            libc::AT_REMOVEDIR,
        )
    } < 0
    {
        return Err(io_error(
            "delete_failed",
            &build_path,
            std::io::Error::last_os_error(),
        ));
    }
    Ok(DeleteOutcome::Removed)
}
