//! Opening orphan directories and files without following links.

use super::*;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_root_directory() -> std::io::Result<File> {
    let path = CString::new("/").expect("static root path has no NUL");
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    // SAFETY: `path` is NUL-terminated and the returned descriptor is owned below.
    let fd = unsafe { libc::open(path.as_ptr(), flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `open` returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_directory_at(parent_fd: RawFd, name: &CString) -> std::io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW;
    // SAFETY: `parent_fd` is held open and `name` is one component. No symlink
    // is followed at the directory entry being opened.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `openat` returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_directory_chain(
    path: &Path,
) -> std::io::Result<(Vec<File>, Vec<OrphanDirectoryBinding>)> {
    let mut directories = vec![open_root_directory()?];
    let mut bindings = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => {
                let parent = directories.last().expect("root descriptor is present");
                let name = c_name(name)?;
                let child = open_directory_at(parent.as_raw_fd(), &name)?;
                let metadata = child.metadata()?;
                bindings.push(OrphanDirectoryBinding {
                    parent_fd: parent.as_raw_fd(),
                    name,
                    identity: unix_file_identity(&metadata),
                });
                directories.push(child);
            }
            Component::ParentDir | Component::Prefix(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "directory chain is not a normalized absolute path",
                ));
            }
        }
    }
    Ok((directories, bindings))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_regular_file_at(parent_fd: RawFd, name: &CString) -> std::io::Result<File> {
    let flags = libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    // SAFETY: `parent_fd` is live and `name` is a single component; the final
    // component cannot redirect through a symlink.
    let fd = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `openat` returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}
