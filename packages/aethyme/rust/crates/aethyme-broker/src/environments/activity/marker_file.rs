//! Opening marker files without following replaced paths.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub(super) fn open_busy_marker(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    options.open(path)
}

pub(super) fn same_file_identity(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        left.file_type().is_file() == right.file_type().is_file()
            && left.file_type().is_dir() == right.file_type().is_dir()
            && left.len() == right.len()
            && left.modified().ok() == right.modified().ok()
    }
}

pub(super) fn same_path_entry(path: &Path, expected: &fs::Metadata) -> bool {
    fs::symlink_metadata(path).is_ok_and(|current| same_file_identity(expected, &current))
}

pub(super) fn marker_started_at_ms(metadata: &fs::Metadata) -> Option<u128> {
    metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|elapsed| elapsed.as_millis())
}
