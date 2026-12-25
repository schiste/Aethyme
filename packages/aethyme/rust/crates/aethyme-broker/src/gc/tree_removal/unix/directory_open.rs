//! Opening directories without following links.

use super::*;

pub(super) fn open_directory_at(parent_fd: RawFd, name: &CString) -> io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    // SAFETY: `parent_fd` is an open directory and `name` is a single
    // component. `O_NOFOLLOW|O_DIRECTORY` refuses a symlink replacement.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `openat` returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(super) fn open_directory_chain(path: &Path) -> io::Result<File> {
    let mut current = open_root_directory()?;
    for component in path.components() {
        match component {
            Component::Normal(name) => {
                current = open_directory_at(current.as_raw_fd(), &c_name(name)?)?;
            }
            Component::RootDir | Component::CurDir => continue,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "canonical parent contains an unsafe path component",
                ));
            }
        }
    }
    Ok(current)
}

pub(super) fn open_root_directory() -> io::Result<File> {
    let path = CString::new("/").expect("static root path has no NUL");
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    // SAFETY: `path` is NUL-terminated and the returned descriptor is
    // immediately owned by `File`.
    let fd = unsafe { libc::open(path.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `open` returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub(super) fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path component contains NUL"))
}
