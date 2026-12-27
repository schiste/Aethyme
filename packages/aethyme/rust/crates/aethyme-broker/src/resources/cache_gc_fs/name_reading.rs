//! Reading directory names through a handle.

use super::*;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn c_name(name: &OsStr, path: &Path) -> Result<CString, CacheGcFsError> {
    CString::new(name.as_bytes()).map_err(|_| {
        CacheGcFsError::new(
            "unsafe_path",
            format!(
                "{} contains a NUL byte in a directory entry",
                path.display()
            ),
        )
    })
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn read_names(
    fd: libc::c_int,
    path: &Path,
    budget: &Budget,
) -> Result<Vec<OsString>, CacheGcFsError> {
    budget.check()?;
    // SAFETY: `fd` is an open directory. `dup` returns a separate descriptor
    // for `fdopendir`, leaving the caller's OwnedFd untouched.
    let duplicate = unsafe { libc::dup(fd) };
    if duplicate < 0 {
        return Err(io_error(
            "directory_unreadable",
            path,
            std::io::Error::last_os_error(),
        ));
    }
    // SAFETY: `duplicate` is a newly owned descriptor referring to a
    // directory; `fdopendir` takes ownership on success.
    let stream = unsafe { libc::fdopendir(duplicate) };
    if stream.is_null() {
        // SAFETY: fdopendir failed and did not take ownership of `duplicate`.
        unsafe { libc::close(duplicate) };
        return Err(io_error(
            "directory_unreadable",
            path,
            std::io::Error::last_os_error(),
        ));
    }
    let mut names = Vec::new();
    let result = loop {
        if let Err(error) = budget.check() {
            break Err(error);
        }
        fs::set_errno(0);
        // SAFETY: `stream` is live and uniquely owned by this function until
        // closed below; readdir returns either null or a borrowed dirent.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            let errno = fs::get_errno();
            if errno == 0 {
                break Ok(());
            }
            break Err(io_error(
                "directory_unreadable",
                path,
                std::io::Error::from_raw_os_error(errno),
            ));
        }
        // SAFETY: POSIX dirent names are NUL terminated and valid while the
        // stream remains open; the bytes are copied before the next readdir.
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        if budget.entries.saturating_add(names.len()) >= MAX_ENTRIES {
            break Err(CacheGcFsError::new(
                "entry_limit",
                "environment cache filesystem operation exceeded its entry limit",
            ));
        }
        names.push(OsString::from_vec(name.to_vec()));
    };
    // SAFETY: this function owns the DIR stream and closes it exactly once.
    let close_result = unsafe { libc::closedir(stream) };
    if close_result < 0 && result.is_ok() {
        return Err(io_error(
            "directory_unreadable",
            path,
            std::io::Error::last_os_error(),
        ));
    }
    result?;
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    Ok(names)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn list_entries(
    fd: libc::c_int,
    path: &Path,
    device: u64,
    budget: &mut Budget,
) -> Result<Vec<Entry>, CacheGcFsError> {
    let names = read_names(fd, path, budget)?;
    let mut entries = Vec::with_capacity(names.len());
    for name in names {
        budget.visit()?;
        let child_path = path.join(&name);
        let c_name = c_name(&name, &child_path)?;
        let stat = fs::stat_at(fd, &c_name, libc::AT_SYMLINK_NOFOLLOW)
            .map_err(|error| io_error("entry_unreadable", &child_path, error))?;
        if fs::device_id(&stat) != device {
            return Err(CacheGcFsError::new(
                "unsafe_path",
                format!("{} crosses onto another filesystem", child_path.display()),
            ));
        }
        entries.push(Entry { name, c_name, stat });
    }
    Ok(entries)
}
