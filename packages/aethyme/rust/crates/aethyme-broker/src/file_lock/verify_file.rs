//! Checking a named lock file.

use super::*;

pub(super) fn verify_named_lock_file(path: &Path, opened: &File) -> io::Result<()> {
    let named = std::fs::symlink_metadata(path)?;
    let opened = opened.metadata()?;
    if !named.file_type().is_file() || !opened.file_type().is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "worktree lifecycle lock is not a regular file: {}",
                path.display()
            ),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if named.dev() != opened.dev()
            || named.ino() != opened.ino()
            || named.nlink() != 1
            || opened.nlink() != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "worktree lifecycle lock path changed while it was opened: {}",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}
