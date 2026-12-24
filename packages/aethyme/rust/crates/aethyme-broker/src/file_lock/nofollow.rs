//! Opening lock files without following links.

use super::*;

pub(super) fn ensure_real_directory(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "broker runtime path is not a real directory: {}",
                path.display()
            ),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match std::fs::create_dir(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let metadata = std::fs::symlink_metadata(path)?;
            if metadata.file_type().is_dir() {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "broker runtime path changed while it was created: {}",
                        path.display()
                    ),
                ))
            }
        }
        Err(error) => Err(error),
    }
}

pub(super) fn open_lock_file_nofollow(path: &Path) -> io::Result<File> {
    open_lock_file_nofollow_with(path, true)
}

/// Open a lock file that must already exist: a missing path is `NotFound`,
/// never a fresh file. A caller whose layout may have been removed since it
/// initialized it re-initializes on `NotFound` rather than creating a lock
/// with no marker directory beside it.
pub(super) fn open_existing_lock_file_nofollow(path: &Path) -> io::Result<File> {
    open_lock_file_nofollow_with(path, false)
}

fn open_lock_file_nofollow_with(path: &Path, create: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .create(create)
        .read(true)
        .write(true)
        .truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the reparse point itself. `verify_named_lock_file` rejects it
        // after open rather than following it to an unrelated lock target.
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}
