//! Opening child directories without following links.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn open_child_directory(
    parent: libc::c_int,
    entry: &Entry,
    parent_path: &Path,
    device: u64,
) -> Result<OwnedFd, CacheGcFsError> {
    let path = parent_path.join(&entry.name);
    if fs::file_type(&entry.stat) != libc::S_IFDIR {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!("{} is not a directory", path.display()),
        ));
    }
    let child = fs::openat_directory(parent, &entry.c_name, &path)
        .map_err(|error| CacheGcFsError::new("unsafe_path", error.to_string()))?;
    let opened = fs::fstat(child.as_raw_fd(), &path)
        .map_err(|error| CacheGcFsError::new("entry_unreadable", error.to_string()))?;
    verify_same(&entry.stat, &opened, &path)?;
    if fs::device_id(&opened) != device {
        return Err(CacheGcFsError::new(
            "unsafe_path",
            format!("{} crosses onto another filesystem", path.display()),
        ));
    }
    verify_same_mount(parent, parent_path, child.as_raw_fd(), &path)?;
    Ok(child)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn optional_directory(
    parent: libc::c_int,
    parent_path: &Path,
    name: &str,
    device: u64,
) -> Result<Option<OwnedFd>, CacheGcFsError> {
    let c_name = CString::new(name).expect("constant has no NUL");
    let path = parent_path.join(name);
    let before = match fs::stat_at(parent, &c_name, libc::AT_SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("entry_unreadable", &path, error)),
    };
    let entry = Entry {
        name: OsString::from(name),
        c_name,
        stat: before,
    };
    Ok(Some(open_child_directory(
        parent,
        &entry,
        parent_path,
        device,
    )?))
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn open_relative_directory(
    cache: &CacheRoot,
    relative: [&str; 3],
) -> Result<Option<OpenedBuildDirectory>, CacheGcFsError> {
    let builds_name = CString::new("builds").expect("constant has no NUL");
    let builds_path = cache.path.join("builds");
    let builds_stat = match fs::stat_at(
        cache.fd.as_raw_fd(),
        &builds_name,
        libc::AT_SYMLINK_NOFOLLOW,
    ) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("entry_unreadable", &builds_path, error)),
    };
    let builds_entry = Entry {
        name: OsString::from("builds"),
        c_name: builds_name,
        stat: builds_stat,
    };
    let mut current = open_child_directory(
        cache.fd.as_raw_fd(),
        &builds_entry,
        &cache.path,
        cache.device,
    )?;
    let mut current_path = builds_path;
    let mut last_parent = None;
    let mut last_name = CString::new("").expect("constant has no NUL");
    let mut last_stat = None;
    for component in relative {
        let name = CString::new(component).map_err(|_| {
            CacheGcFsError::new("unsafe_path", "cache candidate component contains NUL")
        })?;
        let child_path = current_path.join(component);
        let stat = match fs::stat_at(current.as_raw_fd(), &name, libc::AT_SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error("entry_unreadable", &child_path, error)),
        };
        if fs::file_type(&stat) != libc::S_IFDIR {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                format!("{} is not a directory", child_path.display()),
            ));
        }
        let entry = Entry {
            name: OsString::from(component),
            c_name: name.clone(),
            stat,
        };
        let child = open_child_directory(current.as_raw_fd(), &entry, &current_path, cache.device)?;
        last_parent = Some(current);
        last_name = name;
        last_stat = Some(stat);
        current = child;
        current_path = child_path;
    }
    let parent = last_parent.expect("three relative components include a parent");
    Ok(Some((
        current,
        last_stat.expect("three relative components include a final stat"),
        parent,
        last_name,
        current_path,
    )))
}
