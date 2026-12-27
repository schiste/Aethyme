//! Private coordination files and directories.

use super::*;

pub(super) fn refusal(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

pub(crate) fn owner() -> u32 {
    // SAFETY: geteuid takes no pointers and has no preconditions.
    unsafe { libc::geteuid() }
}

/// Open a private permanent coordination file without following a symlink.
pub(crate) fn private_coordination_file(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let opened = file.metadata()?;
    let named = fs::symlink_metadata(path)?;
    if !opened.is_file()
        || opened.uid() != owner()
        || opened.mode() & 0o077 != 0
        || opened.nlink() != 1
        || (opened.dev(), opened.ino()) != (named.dev(), named.ino())
    {
        return Err(refusal("unsafe service coordination file"));
    }
    Ok(file)
}

pub(crate) fn private_directory(path: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != owner() || metadata.mode() & 0o077 != 0 {
        return Err(refusal(
            "service directory must be owned by this user with mode 0700",
        ));
    }
    if path.canonicalize()? != path {
        return Err(refusal(
            "service directory must be an absolute canonical path",
        ));
    }
    Ok(metadata)
}
