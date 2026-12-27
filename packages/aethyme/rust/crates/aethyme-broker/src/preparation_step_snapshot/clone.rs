//! Cloning a tree.

use super::*;

/// Clone a file or directory tree, symlinks kept as symlinks.
pub(super) fn clone_tree(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        if clone_directory_at_once(source, destination).is_ok() {
            return Ok(());
        }
    }
    clone_tree_walk(source, destination)
}

/// APFS clones a whole directory tree in one call, which is far cheaper than
/// a call per file; symlinks are cloned as symlinks (`CLONE_NOFOLLOW`).
#[cfg(target_os = "macos")]
fn clone_directory_at_once(source: &Path, destination: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    const CLONE_NOFOLLOW: u32 = 0x0001;
    let source = CString::new(source.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let destination = CString::new(destination.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both arguments are valid NUL-terminated strings that outlive
    // the call; clonefile(2) only reads them.
    if unsafe { libc::clonefile(source.as_ptr(), destination.as_ptr(), CLONE_NOFOLLOW) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn clone_tree_walk(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    let kind = metadata.file_type();
    if kind.is_symlink() {
        #[cfg(unix)]
        {
            return std::os::unix::fs::symlink(fs::read_link(source)?, destination);
        }
        #[cfg(not(unix))]
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "symlinks cannot be cloned on this platform",
            ));
        }
    }
    if kind.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            clone_tree_walk(&entry.path(), &destination.join(entry.file_name()))?;
        }
        fs::set_permissions(destination, metadata.permissions())?;
        return Ok(());
    }
    if kind.is_file() {
        return package_store::clone_file(source, destination);
    }
    Err(io::Error::other("special files cannot be cloned"))
}
