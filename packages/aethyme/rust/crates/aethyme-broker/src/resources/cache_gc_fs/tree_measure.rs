//! Measuring a tree.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn tree_measure(
    root_fd: &OwnedFd,
    root_path: &Path,
    root_stat: &libc::stat,
    device: u64,
    budget: &mut Budget,
) -> Result<TreeMeasure, CacheGcFsError> {
    fn walk(
        fd: libc::c_int,
        path: &Path,
        initial_stat: &libc::stat,
        depth: usize,
        device: u64,
        budget: &mut Budget,
        total: &mut TreeMeasure,
    ) -> Result<(), CacheGcFsError> {
        budget.check()?;
        if depth > MAX_DEPTH {
            return Err(CacheGcFsError::new(
                "depth_limit",
                format!("{} exceeds the cache scan depth limit", path.display()),
            ));
        }
        let entries = list_entries(fd, path, device, budget)?;
        for entry in entries {
            budget.check()?;
            total.inodes = total.inodes.checked_add(1).ok_or_else(|| {
                CacheGcFsError::new("size_overflow", "cache inode count overflowed")
            })?;
            let child_path = path.join(&entry.name);
            match fs::file_type(&entry.stat) {
                libc::S_IFDIR => {
                    let child = open_child_directory(fd, &entry, path, device)?;
                    walk(
                        child.as_raw_fd(),
                        &child_path,
                        &entry.stat,
                        depth + 1,
                        device,
                        budget,
                        total,
                    )?;
                    let after = fs::fstat(child.as_raw_fd(), &child_path).map_err(|error| {
                        CacheGcFsError::new("entry_unreadable", error.to_string())
                    })?;
                    verify_same(&entry.stat, &after, &child_path)?;
                    let named_after = fs::stat_at(fd, &entry.c_name, libc::AT_SYMLINK_NOFOLLOW)
                        .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
                    verify_same(&entry.stat, &named_after, &child_path)?;
                }
                libc::S_IFREG => {
                    let file =
                        fs::openat_regular(fd, &entry.c_name, &child_path).map_err(|error| {
                            CacheGcFsError::new("entry_unreadable", error.to_string())
                        })?;
                    let opened = fs::fstat(file.as_raw_fd(), &child_path).map_err(|error| {
                        CacheGcFsError::new("entry_unreadable", error.to_string())
                    })?;
                    verify_same(&entry.stat, &opened, &child_path)?;
                    verify_same_mount(fd, path, file.as_raw_fd(), &child_path)?;
                    let named_after = fs::stat_at(fd, &entry.c_name, libc::AT_SYMLINK_NOFOLLOW)
                        .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
                    verify_same(&entry.stat, &named_after, &child_path)?;
                    let size = u64::try_from(entry.stat.st_size).map_err(|_| {
                        CacheGcFsError::new("size_invalid", "cache entry has a negative size")
                    })?;
                    total.bytes = total.bytes.checked_add(size).ok_or_else(|| {
                        CacheGcFsError::new("size_overflow", "cache byte total overflowed")
                    })?;
                }
                // Symlinks and other leaf objects are counted by their own
                // metadata and are never opened or followed.
                _ => {
                    let named_after = fs::stat_at(fd, &entry.c_name, libc::AT_SYMLINK_NOFOLLOW)
                        .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
                    verify_same(&entry.stat, &named_after, &child_path)?;
                    let size = u64::try_from(entry.stat.st_size).map_err(|_| {
                        CacheGcFsError::new("size_invalid", "cache entry has a negative size")
                    })?;
                    total.bytes = total.bytes.checked_add(size).ok_or_else(|| {
                        CacheGcFsError::new("size_overflow", "cache byte total overflowed")
                    })?;
                }
            }
        }
        let after = fs::fstat(fd, path)
            .map_err(|error| CacheGcFsError::new("entry_unreadable", error.to_string()))?;
        verify_same(initial_stat, &after, path)
    }

    if fs::file_type(root_stat) != libc::S_IFDIR {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!("{} is not a build directory", root_path.display()),
        ));
    }
    let mut total = TreeMeasure {
        bytes: 0,
        inodes: 0,
    };
    walk(
        root_fd.as_raw_fd(),
        root_path,
        root_stat,
        0,
        device,
        budget,
        &mut total,
    )?;
    Ok(total)
}
