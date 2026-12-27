//! Removing a marker that was just created, and syncing the directory.

use super::*;

pub(super) fn remove_new_marker(path: &Path, file: &File, marker_dir: &Path) -> io::Result<()> {
    super::super::verify_named_lock_file(path, file)?;
    fs::remove_file(path)?;
    sync_directory(marker_dir)
}

pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "artifact-use admission requires durable directory sync",
        ))
    }
}
