//! The counted walk.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(clippy::too_many_arguments)]
pub(super) fn directory_inventory_fd_relative_walk_counted<F>(
    path: &Path,
    limits: SharedCacheScanLimits,
    stop_above_bytes: Option<u64>,
    concurrency: SharedCacheScanConcurrency,
    mut before_open: F,
    progress: &mut dyn FnMut(bool) -> Result<(), PreparationError>,
    on_entry: &mut dyn FnMut(u64, u64) -> Result<(), PreparationError>,
    counted: &mut SharedCacheWalkCounts,
) -> Result<SharedCacheInventory, PreparationError>
where
    F: FnMut(SharedCacheScanOpenTarget),
{
    use std::mem::MaybeUninit;

    let concurrent = concurrency == SharedCacheScanConcurrency::Concurrent;
    let vanished = |error: &std::io::Error| {
        concurrent
            && matches!(
                error.raw_os_error(),
                Some(libc::ENOENT) | Some(libc::ENOTDIR) | Some(libc::ELOOP)
            )
    };

    let started = Instant::now();
    let root_metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(SharedCacheInventory::Absent);
        }
        Err(source) => return Err(shared_cache_scan_io_refusal(path, &source)),
    };
    if root_metadata.file_type().is_symlink() {
        return Err(shared_cache_scan_refusal(
            path,
            "cache store root is a symlink",
        ));
    }
    if !root_metadata.is_dir() {
        return Err(shared_cache_scan_refusal(
            path,
            "cache store root is not a directory",
        ));
    }
    if limits.max_depth == 0 {
        return Err(shared_cache_scan_refusal(
            path,
            "cache inventory directory depth limit was exceeded",
        ));
    }
    if shared_cache_scan_deadline_exceeded(started, limits) {
        return Ok(SharedCacheInventory::BoundedIncomplete {
            observed_bytes_lower_bound: 0,
            limit: SharedCacheInventoryLimit::Time,
        });
    }
    if limits.max_entries == 0 {
        return Ok(SharedCacheInventory::BoundedIncomplete {
            observed_bytes_lower_bound: 0,
            limit: SharedCacheInventoryLimit::Entries,
        });
    }

    let path_c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| shared_cache_scan_refusal(path, "cache store path is invalid"))?;
    let flags =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    before_open(SharedCacheScanOpenTarget::Root);
    // SAFETY: path_c is NUL-terminated and flags request a directory without
    // following the final path component if it is a symlink.
    let root_fd = unsafe { libc::open(path_c.as_ptr(), flags) };
    if root_fd < 0 {
        let source = std::io::Error::last_os_error();
        if source.kind() == std::io::ErrorKind::NotFound {
            return Ok(SharedCacheInventory::Absent);
        }
        return Err(shared_cache_scan_io_refusal(path, &source));
    }

    let mut root_stat = MaybeUninit::<libc::stat>::uninit();
    // SAFETY: root_fd is open and root_stat is writable storage for stat.
    if unsafe { libc::fstat(root_fd, root_stat.as_mut_ptr()) } != 0 {
        let source = std::io::Error::last_os_error();
        // SAFETY: fd was opened above and has not transferred to fdopendir.
        unsafe { libc::close(root_fd) };
        return Err(shared_cache_scan_io_refusal(path, &source));
    }
    // SAFETY: successful fstat initialized the structure.
    let root_stat = unsafe { root_stat.assume_init() };
    if root_stat.st_mode & libc::S_IFMT != libc::S_IFDIR
        || shared_cache_stat_device(root_stat.st_dev) != Some(root_metadata.dev())
        || root_stat.st_ino != root_metadata.ino()
    {
        // SAFETY: fd was opened above and has not transferred to fdopendir.
        unsafe { libc::close(root_fd) };
        return Err(shared_cache_scan_refusal(
            path,
            "cache store root changed during inventory",
        ));
    }
    let root_device = root_stat.st_dev;
    let root_stream = SharedCacheDirectoryStream::from_owned_fd(root_fd, path)?;
    let mut pending = vec![SharedCacheDirectoryFrame {
        stream: root_stream,
    }];
    let mut visited_entries = 0_usize;
    let mut bytes = 0_u64;

    loop {
        progress(false)?;
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        let Some(frame) = pending.last_mut() else {
            break;
        };
        let name = frame.stream.next_name(path)?;
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        let Some(name) = name else {
            pending.pop();
            continue;
        };
        if name.as_bytes() == b"." || name.as_bytes() == b".." {
            continue;
        }
        visited_entries = visited_entries.checked_add(1).ok_or_else(|| {
            shared_cache_scan_refusal(path, "cache inventory entry count overflowed")
        })?;
        cache_activity::observe(visited_entries as u64, Some(bytes));
        counted.entries = visited_entries as u64;
        on_entry(visited_entries as u64, bytes)?;
        if visited_entries > limits.max_entries {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Entries,
            });
        }

        let parent_fd = pending
            .last()
            .expect("nonempty directory stack")
            .stream
            .fd(path)?;
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        let mut entry_stat = MaybeUninit::<libc::stat>::uninit();
        // SAFETY: parent_fd is owned by the live stream, name is NUL-terminated,
        // and entry_stat is writable storage. AT_SYMLINK_NOFOLLOW classifies
        // links without opening their target.
        if unsafe {
            libc::fstatat(
                parent_fd,
                name.as_ptr(),
                entry_stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            let source = std::io::Error::last_os_error();
            if vanished(&source) {
                // Removed by a concurrent writer after it was listed.
                counted.skipped += 1;
                continue;
            }
            return Err(shared_cache_scan_io_refusal(path, &source));
        }
        if shared_cache_scan_deadline_exceeded(started, limits) {
            return Ok(SharedCacheInventory::BoundedIncomplete {
                observed_bytes_lower_bound: bytes,
                limit: SharedCacheInventoryLimit::Time,
            });
        }
        // SAFETY: successful fstatat initialized the structure.
        let entry_stat = unsafe { entry_stat.assume_init() };
        if entry_stat.st_dev != root_device {
            return Err(shared_cache_scan_refusal(
                path,
                "cache inventory crossed a filesystem boundary",
            ));
        }
        let entry_type = entry_stat.st_mode & libc::S_IFMT;
        match entry_type {
            libc::S_IFDIR => {
                if pending.len() >= limits.max_depth {
                    return Err(shared_cache_scan_refusal(
                        path,
                        "cache inventory directory depth limit was exceeded",
                    ));
                }
                if shared_cache_scan_deadline_exceeded(started, limits) {
                    return Ok(SharedCacheInventory::BoundedIncomplete {
                        observed_bytes_lower_bound: bytes,
                        limit: SharedCacheInventoryLimit::Time,
                    });
                }
                before_open(SharedCacheScanOpenTarget::Child);
                // SAFETY: name is NUL-terminated and parent_fd remains live.
                let child_fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
                if child_fd < 0 {
                    let source = std::io::Error::last_os_error();
                    if vanished(&source) {
                        // Removed or replaced by a concurrent writer.
                        counted.skipped += 1;
                        continue;
                    }
                    return Err(shared_cache_scan_io_refusal(path, &source));
                }
                let mut child_stat = MaybeUninit::<libc::stat>::uninit();
                // SAFETY: child_fd is open and child_stat is writable storage.
                if unsafe { libc::fstat(child_fd, child_stat.as_mut_ptr()) } != 0 {
                    let source = std::io::Error::last_os_error();
                    // SAFETY: child_fd remains owned here because fdopendir was
                    // not called after the failed fstat.
                    unsafe { libc::close(child_fd) };
                    return Err(shared_cache_scan_io_refusal(path, &source));
                }
                // SAFETY: successful fstat initialized the structure.
                let child_stat = unsafe { child_stat.assume_init() };
                if child_stat.st_mode & libc::S_IFMT != libc::S_IFDIR
                    || child_stat.st_dev != root_device
                    || child_stat.st_dev != entry_stat.st_dev
                    || child_stat.st_ino != entry_stat.st_ino
                {
                    // SAFETY: child_fd remains owned here because fdopendir was
                    // not called after validation failed.
                    unsafe { libc::close(child_fd) };
                    if concurrent && child_stat.st_dev == root_device {
                        // Replaced by a concurrent writer between the listing
                        // and the open; never a filesystem crossing.
                        counted.skipped += 1;
                        continue;
                    }
                    return Err(shared_cache_scan_refusal(
                        path,
                        "cache directory changed or crossed a filesystem boundary",
                    ));
                }
                let child = SharedCacheDirectoryStream::from_owned_fd(child_fd, path)?;
                if shared_cache_scan_deadline_exceeded(started, limits) {
                    return Ok(SharedCacheInventory::BoundedIncomplete {
                        observed_bytes_lower_bound: bytes,
                        limit: SharedCacheInventoryLimit::Time,
                    });
                }
                pending.push(SharedCacheDirectoryFrame { stream: child });
            }
            libc::S_IFREG | libc::S_IFLNK => {
                let size = u64::try_from(entry_stat.st_size).map_err(|_| {
                    shared_cache_scan_refusal(path, "cache entry has an invalid size")
                })?;
                bytes = bytes.checked_add(size).ok_or_else(|| {
                    shared_cache_scan_refusal(path, "cache inventory byte count overflowed")
                })?;
                if stop_above_bytes.is_some_and(|limit| bytes > limit) {
                    cache_activity::observe(visited_entries as u64, Some(bytes));
                    return Ok(SharedCacheInventory::OverBudget {
                        observed_bytes_lower_bound: bytes,
                    });
                }
            }
            _ => {
                return Err(shared_cache_scan_refusal(
                    path,
                    "cache inventory contains a special file",
                ));
            }
        }
    }

    Ok(SharedCacheInventory::Complete { bytes })
}
