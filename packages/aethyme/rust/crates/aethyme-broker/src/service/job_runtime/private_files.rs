//! Identity and permissions of the runtime's private files.

use super::*;

pub(super) fn identity(metadata: &fs::Metadata) -> FileIdentity {
    FileIdentity {
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

pub(super) fn private_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != owner()
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
        || identity(&metadata) != identity(&fs::symlink_metadata(path)?)
    {
        return Err(io::Error::other("unsafe service job file"));
    }
    Ok(file)
}

// Once SQLite owns a connection, do not open and close another descriptor for
// its database inode: POSIX closes can release that process's live locks.
pub(super) fn named_private_file(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file()
        || metadata.uid() != owner()
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::other("unsafe service job file"));
    }
    Ok(metadata)
}
